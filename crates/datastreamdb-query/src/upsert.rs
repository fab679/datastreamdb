//! Conditional DQL query-and-mutate execution.

use std::collections::HashMap;
use std::sync::Arc;

use datastreamdb_posting::{LocalCache, PostingEngine};

use crate::errors::{QueryError, Result};
use crate::mutation::UidAllocator;
use crate::process::ExecCtx;
use crate::request::QueryRequest;
use crate::subgraph::VarValue;

struct VariableSnapshot {
    length: i64,
    is_uid: bool,
    uids: Vec<u64>,
    values: datastreamdb_types::ShardedMap,
}

fn uid_variable_name(value: &str) -> Option<String> {
    value
        .strip_prefix("uid(")
        .and_then(|value| value.strip_suffix(')'))
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
}

fn val_variable_name(value: &str) -> Option<String> {
    value
        .strip_prefix("val(")
        .and_then(|value| value.strip_suffix(')'))
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
}

/// Runs a DQL upsert request.
///
/// Conditions support `eq`, `gt`, `ge`, `lt`, and `le` over integers and
/// `len(variable)` values, combined with `AND`, `OR`, parentheses, and `not`.
/// Mutation `uid(variable)` references are expanded from UID query variables.
/// Mutation `val(variable)` references use scalar values in query-result order
/// and must have one value for each mutation subject.
///
/// # Errors
///
/// Returns [`QueryError`] when parsing, evaluating a condition, resolving a
/// UID/value variable, querying, or applying a mutation fails.
pub fn execute<S: std::hash::BuildHasher>(
    posting: &Arc<PostingEngine>,
    allocator: &UidAllocator,
    namespace: u64,
    read_ts: u64,
    text: &str,
    variables: HashMap<String, String, S>,
) -> Result<HashMap<String, u64>> {
    let variables = variables.into_iter().collect::<HashMap<_, _>>();
    let request = datastreamdb_dql::parse_dql(text)?;
    if request.query.trim().is_empty() || request.mutations.is_empty() {
        return Err(QueryError::Invalid(
            "upsert requires a query and at least one mutation".to_owned(),
        ));
    }

    let mut prepared = Vec::with_capacity(request.mutations.len());
    let mut need_vars = Vec::new();
    for mutation in request.mutations {
        if !mutation.cond.is_empty() {
            need_vars.extend(ConditionParser::references(&mutation.cond)?);
        }
        let (set, _) = datastreamdb_chunker::parse_rdfs(&mutation.set_nquads)
            .map_err(|err| QueryError::Invalid(format!("bad set block: {err}")))?;
        let (del, _) = datastreamdb_chunker::parse_rdfs(&mutation.del_nquads)
            .map_err(|err| QueryError::Invalid(format!("bad del block: {err}")))?;
        for quad in set.iter().chain(&del) {
            for value in [&quad.subject, &quad.object_id] {
                if let Some(name) = uid_variable_name(value) {
                    need_vars.push(name);
                } else if let Some(name) = val_variable_name(value) {
                    need_vars.push(name);
                } else if value.starts_with("val(") || value.starts_with("uid(") {
                    return Err(QueryError::Invalid(format!(
                        "malformed mutation variable reference {value:?}"
                    )));
                }
            }
        }
        prepared.push((mutation.cond, set, del));
    }

    let parsed = datastreamdb_dql::parse_with_need_vars(
        datastreamdb_dql::Request {
            text: request.query,
            variables,
        },
        &need_vars,
    )?;
    let cache = Arc::new(LocalCache::new(posting.clone(), read_ts));
    let ctx = ExecCtx {
        engine: posting,
        cache,
        namespace,
        debug: false,
    };
    let mut query = QueryRequest::new(ctx, parsed.query, read_ts);
    query.process()?;
    let snapshots = query
        .vars
        .iter()
        .map(|(name, value)| (name.clone(), snapshot(value)))
        .collect::<HashMap<_, _>>();
    drop(query);

    let mut assigned = HashMap::new();
    for (condition, set, del) in prepared {
        if !condition.is_empty() && !ConditionParser::evaluate(&condition, &snapshots)? {
            continue;
        }
        let set = resolve_mutation_variables(set, &snapshots)?;
        let del = resolve_mutation_variables(del, &snapshots)?;
        let mut mutation_assigned = apply_mutations(posting, allocator, namespace, &set, &del)?;
        assigned.extend(mutation_assigned.drain());
    }
    Ok(assigned)
}

fn snapshot(value: &VarValue) -> VariableSnapshot {
    let uids = value
        .uids
        .as_ref()
        .map_or_else(Vec::new, |uids| uids.uids.clone());
    let length = value
        .uids
        .as_ref()
        .map_or_else(|| value.vals.len(), |uids| uids.uids.len());
    VariableSnapshot {
        length: i64::try_from(length).unwrap_or(i64::MAX),
        is_uid: value.uids.is_some(),
        uids,
        values: value.vals.clone(),
    }
}

fn apply_mutations(
    posting: &Arc<PostingEngine>,
    allocator: &UidAllocator,
    namespace: u64,
    set: &[datastreamdb_chunker::NQuad],
    del: &[datastreamdb_chunker::NQuad],
) -> Result<HashMap<String, u64>> {
    use datastreamdb_proto::EdgeOp;

    let mut assigned = HashMap::new();
    if !set.is_empty() {
        let edges = crate::mutation::to_directed_edges_shared(
            posting,
            allocator,
            namespace,
            set,
            EdgeOp::Set,
            &mut assigned,
        )?;
        crate::mutation::apply_mutations(posting, &edges)?;
    }
    if !del.is_empty() {
        let edges = crate::mutation::to_directed_edges_shared(
            posting,
            allocator,
            namespace,
            del,
            EdgeOp::Del,
            &mut assigned,
        )?;
        crate::mutation::apply_mutations(posting, &edges)?;
    }
    Ok(assigned)
}

fn resolve_mutation_variables(
    quads: Vec<datastreamdb_chunker::NQuad>,
    variables: &HashMap<String, VariableSnapshot>,
) -> Result<Vec<datastreamdb_chunker::NQuad>> {
    let mut resolved = Vec::new();
    for quad in quads {
        let subjects = uid_values(&quad.subject, variables)?;
        if let Some(name) = val_variable_name(&quad.object_id) {
            let Some(variable) = variables.get(&name) else {
                return Err(QueryError::Invalid(format!(
                    "upsert mutation references undefined value variable {name}"
                )));
            };
            if variable.is_uid {
                return Err(QueryError::Invalid(format!(
                    "upsert mutation references UID variable {name} as a value"
                )));
            }
            for subject in &subjects {
                let uid = subject.parse::<u64>().map_err(|_| {
                    QueryError::Invalid(format!(
                        "value variable {name} requires a UID mutation subject, got {subject:?}"
                    ))
                })?;
                let Some(value) = variable.values.get(uid) else {
                    return Err(QueryError::Invalid(format!(
                        "value variable {name} has no value for mutation subject {uid}"
                    )));
                };
                let mut resolved_quad = quad.clone();
                resolved_quad.subject.clone_from(subject);
                resolved_quad.object_id.clear();
                resolved_quad.object_value = Some(
                    datastreamdb_types::object_value(value.tid, &value.value)
                        .map_err(|err| QueryError::Invalid(err.to_string()))?,
                );
                resolved.push(resolved_quad);
            }
            continue;
        }
        let objects = if quad.object_id.is_empty() {
            vec![String::new()]
        } else {
            uid_values(&quad.object_id, variables)?
        };
        for subject in &subjects {
            for object in &objects {
                let mut resolved_quad = quad.clone();
                resolved_quad.subject.clone_from(subject);
                resolved_quad.object_id.clone_from(object);
                resolved.push(resolved_quad);
            }
        }
    }
    Ok(resolved)
}

fn uid_values(value: &str, variables: &HashMap<String, VariableSnapshot>) -> Result<Vec<String>> {
    let Some(name) = uid_variable_name(value) else {
        if val_variable_name(value).is_some() || value.starts_with("uid(") {
            return Err(QueryError::Invalid(format!(
                "expected UID mutation reference, got {value:?}"
            )));
        }
        return Ok(vec![value.to_owned()]);
    };
    let Some(variable) = variables.get(&name) else {
        return Err(QueryError::Invalid(format!(
            "upsert mutation references undefined UID variable {name}"
        )));
    };
    if !variable.is_uid {
        return Err(QueryError::Invalid(format!(
            "upsert mutation references non-UID variable {name}"
        )));
    }
    Ok(variable.uids.iter().map(u64::to_string).collect())
}

#[derive(Clone, Copy)]
enum Operand {
    Integer(i64),
}

struct ConditionParser<'a> {
    input: &'a str,
    position: usize,
    variables: &'a HashMap<String, VariableSnapshot>,
    references: Vec<String>,
}

impl ConditionParser<'_> {
    fn evaluate(input: &str, variables: &HashMap<String, VariableSnapshot>) -> Result<bool> {
        Self::parse(input, variables).map(|(result, _)| result)
    }

    fn references(input: &str) -> Result<Vec<String>> {
        Self::parse(input, &HashMap::new()).map(|(_, references)| references)
    }

    fn parse(
        input: &str,
        variables: &HashMap<String, VariableSnapshot>,
    ) -> Result<(bool, Vec<String>)> {
        let input = input.trim().strip_prefix("@if").unwrap_or(input.trim());
        let mut parser = ConditionParser {
            input,
            position: 0,
            variables,
            references: Vec::new(),
        };
        let result = parser.parse_or()?;
        parser.skip_space();
        if parser.position != parser.input.len() {
            return Err(Self::invalid("unexpected trailing condition input"));
        }
        Ok((result, parser.references))
    }

    fn parse_or(&mut self) -> Result<bool> {
        let mut result = self.parse_and()?;
        loop {
            self.skip_space();
            if !self.take_keyword("OR") {
                return Ok(result);
            }
            let right = self.parse_and()?;
            result |= right;
        }
    }

    fn parse_and(&mut self) -> Result<bool> {
        let mut result = self.parse_unary()?;
        loop {
            self.skip_space();
            if !self.take_keyword("AND") {
                return Ok(result);
            }
            let right = self.parse_unary()?;
            result &= right;
        }
    }

    fn parse_unary(&mut self) -> Result<bool> {
        self.skip_space();
        if self.take_keyword("not") {
            self.expect('(')?;
            let result = self.parse_or()?;
            self.expect(')')?;
            return Ok(!result);
        }
        if self.take('(') {
            let result = self.parse_or()?;
            self.expect(')')?;
            return Ok(result);
        }

        let operator = self.identifier()?;
        if !matches!(operator.as_str(), "eq" | "gt" | "ge" | "lt" | "le") {
            return Err(Self::invalid("unsupported condition operator"));
        }
        self.expect('(')?;
        let left = self.operand()?;
        self.expect(',')?;
        let right = self.operand()?;
        self.expect(')')?;
        let (Operand::Integer(left), Operand::Integer(right)) = (left, right);
        Ok(match operator.as_str() {
            "eq" => left == right,
            "gt" => left > right,
            "ge" => left >= right,
            "lt" => left < right,
            "le" => left <= right,
            _ => unreachable!("operator is validated above"),
        })
    }

    fn operand(&mut self) -> Result<Operand> {
        self.skip_space();
        let remaining = &self.input[self.position..];
        if remaining.starts_with("len") {
            self.position += 3;
            self.expect('(')?;
            let name = self.identifier()?;
            self.expect(')')?;
            self.references.push(name.clone());
            let length = self
                .variables
                .get(&name)
                .map_or(0, |variable| variable.length);
            return Ok(Operand::Integer(length));
        }
        let start = self.position;
        if self.take('-') && !self.peek().is_some_and(|char| char.is_ascii_digit()) {
            return Err(Self::invalid("expected integer in condition"));
        }
        while self.peek().is_some_and(|char| char.is_ascii_digit()) {
            self.position += 1;
        }
        if self.position == start {
            return Err(Self::invalid("expected len(variable) or integer"));
        }
        self.input[start..self.position]
            .parse::<i64>()
            .map(Operand::Integer)
            .map_err(|_| Self::invalid("integer is outside supported range"))
    }

    fn identifier(&mut self) -> Result<String> {
        self.skip_space();
        let start = self.position;
        while self
            .peek()
            .is_some_and(|char| char.is_ascii_alphanumeric() || char == '_' || char == '$')
        {
            self.position += 1;
        }
        if self.position == start {
            return Err(Self::invalid("expected identifier"));
        }
        Ok(self.input[start..self.position].to_owned())
    }

    fn take_keyword(&mut self, keyword: &str) -> bool {
        self.skip_space();
        let remaining = &self.input[self.position..];
        if remaining
            .get(..keyword.len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(keyword))
            && remaining[keyword.len()..]
                .chars()
                .next()
                .is_none_or(|char| !char.is_ascii_alphanumeric() && char != '_')
        {
            self.position += keyword.len();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, expected: char) -> Result<()> {
        self.skip_space();
        if self.take(expected) {
            Ok(())
        } else {
            Err(Self::invalid(&format!("expected '{expected}'")))
        }
    }

    fn take(&mut self, expected: char) -> bool {
        if self.peek() == Some(expected) {
            self.position += expected.len_utf8();
            true
        } else {
            false
        }
    }

    fn peek(&self) -> Option<char> {
        self.input[self.position..].chars().next()
    }

    fn skip_space(&mut self) {
        while self.peek().is_some_and(|char| char.is_ascii_whitespace()) {
            self.position += self.peek().expect("checked").len_utf8();
        }
    }

    fn invalid(message: &str) -> QueryError {
        QueryError::Invalid(format!("invalid upsert condition: {message}"))
    }
}

#[cfg(test)]
mod tests {
    use super::{ConditionParser, VariableSnapshot};
    use std::collections::HashMap;

    fn variables() -> HashMap<String, VariableSnapshot> {
        HashMap::from([
            (
                "one".to_owned(),
                VariableSnapshot {
                    length: 1,
                    is_uid: true,
                    uids: vec![1],
                    values: datastreamdb_types::ShardedMap::new(),
                },
            ),
            (
                "many".to_owned(),
                VariableSnapshot {
                    length: 3,
                    is_uid: true,
                    uids: vec![1, 2, 3],
                    values: datastreamdb_types::ShardedMap::new(),
                },
            ),
        ])
    }

    #[test]
    fn evaluates_nested_upsert_conditions() {
        let variables = variables();
        assert!(
            ConditionParser::evaluate(
                "@if((eq(len(one), 1) OR lt(90, len(many))) AND not(eq(len(many), 0)))",
                &variables,
            )
            .expect("evaluate condition")
        );
        assert!(
            !ConditionParser::evaluate("eq(len(one), 0) OR gt(len(many), 5)", &variables,)
                .expect("evaluate false condition")
        );
    }

    #[test]
    fn discovers_variables_used_by_mutation_guards() {
        assert_eq!(
            ConditionParser::references("eq(len(one), len(many)) AND not(eq(len(three), 0))")
                .expect("collect condition references"),
            ["one", "many", "three"]
        );
    }
}
