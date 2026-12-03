import { describe, it } from 'node:test'
import assert from 'node:assert/strict'

let addon
try {
  addon = (await import('../index.js')).default ?? (await import('../index.js'))
} catch (err) {
  console.log('SKIP: build the addon first (npx napi build --platform):', err.message)
  process.exit(0)
}
const { Instance, version } = addon

describe('datastreamdb-node', () => {
  it('reports a version', () => {
    assert.match(version(), /^\d+\.\d+\.\d+/)
  })

  it('roundtrips put/get through two isolated instances', () => {
    const a = new Instance('{}')
    const b = new Instance('{}')
    assert.notEqual(a.id(), b.id())
    a.put('name', 'Ada')
    assert.equal(a.get('name'), 'Ada')
    assert.equal(b.get('name'), null)
  })

  it('executes the JSON envelope', () => {
    const db = new Instance('{}')
    const res = JSON.parse(db.execute('{"op":"ping"}'))
    assert.equal(res.ok, true)
    assert.equal(res.instance, db.id())
  })

  it('returns stable machine-readable request errors', () => {
    const db = new Instance('{}')
    const success = JSON.parse(db.executeResult('{"op":"ping"}'))
    assert.equal(success.ok, true)
    assert.equal(success.result.instance, db.id())

    const failure = JSON.parse(db.executeResult('{'))
    assert.equal(failure.ok, false)
    assert.equal(failure.error.code, 'bad_request')
    assert.equal(typeof failure.error.message, 'string')
  })

  it('runs embedded DQL relationship queries', () => {
    const db = new Instance('{}')
    db.dqlAlter('name: string @index(exact) .\nemail: string @index(exact) .\nfriend: [uid] @reverse .\ntype Person {\n name\n friend\n}')
    db.dqlMutate('{ set { _:a <name> "Ada" .\n_:b <name> "Bob" .\n_:a <friend> _:b .\n} }')
    const result = db.dqlQuery('{ people(func: eq(name, "Ada")) { name friend { name } } }')
    assert.match(result, /Ada/)
    assert.match(result, /Bob/)

    const bound = db.dqlQueryWithVariables(
      'query find($name: string!) { q(func: eq(name, $name)) { name } }',
      JSON.stringify({ name: 'Bob' }),
    )
    assert.match(bound, /Bob/)

    const schema = JSON.parse(db.dqlSchema())
    assert.ok(schema.predicates.some((pred) => pred.predicate === 'name'))
    const plan = JSON.parse(db.dqlSchemaPlan('name: string @index(exact) .'))
    assert.equal(plan.valid, true)
    assert.equal(plan.predicates[0].action, 'unchanged')
    assert.equal(JSON.parse(db.dqlMigrate('001-base', 'nickname: string .', false)).applied, true)
    assert.equal(JSON.parse(db.dqlMigrate('001-base', 'nickname: string .', false)).applied, false)
    assert.equal(JSON.parse(db.dqlMigrations()).migrations.length, 1)

    const upsert = `upsert {
      query find($email: string!) { matches(func: eq(email, $email)) { matched as uid } }
      mutation @if(eq(len(matched), 0)) {
        set { _:person <email> "ada@example.test" . }
      }
      mutation @if(eq(len(matched), 1)) {
        set { uid(matched) <name> "Ada" . }
      }
    }`
    JSON.parse(db.dqlUpsert(upsert, JSON.stringify({ email: 'ada@example.test' })))
    JSON.parse(db.dqlUpsert(upsert, JSON.stringify({ email: 'ada@example.test' })))
    assert.match(
      db.dqlQuery('{ q(func: eq(email, "ada@example.test")) { email name } }'),
      /Ada/,
    )
  })

  it('previews and applies complete desired schemas explicitly', () => {
    const db = new Instance('{}')
    db.dqlSchemaApplyDesired('name: string .\nage: int .\ntype Person {\n name\n age\n}')
    db.dqlMutate('{ set { _:a <name> "Ada" .\n_:a <age> "37"^^<xs:int> .\n} }')

    const desired = 'name: string .\ntype Person {\n name\n}'
    const diff = JSON.parse(db.dqlSchemaDiff(desired))
    assert.equal(diff.requires_confirmation, true)
    assert.equal(diff.dropped_predicates[0], 'age')
    assert.throws(() => db.dqlSchemaApplyDesired(desired))
    db.dqlSchemaApplyDesired(desired, true)
    assert.equal(JSON.parse(db.dqlQuery('{ q(func: has(age)) { age } }')).q.length, 0)

    db.dqlAlter('obsolete: string .')
    assert.throws(() => db.dqlDropPredicate('obsolete'))
    db.dqlDropPredicate('obsolete', true)
  })

  it('runs embedded GraphQL and subscriptions', () => {
    const db = new Instance('{}')
    db.setGraphqlSchema(`
      type Post @withSubscription {
        id: ID!
        title: String @search(by: [term])
      }
    `)
    const added = JSON.parse(db.graphql('mutation { addPost(input: [{title: "Hello"}]) { numUids } }'))
    assert.equal(added.data.addPost.numUids, 1)

    const sub = db.graphqlSubscribe('subscription { queryPost { title } }')
    const initial = JSON.parse(db.graphqlNext(sub, 0))
    assert.equal(initial.changed, true)

    db.graphql('mutation { addPost(input: [{title: "Second"}]) { numUids } }')
    const changed = JSON.parse(db.graphqlNext(sub, 1000))
    assert.equal(changed.changed, true)
    assert.equal(db.graphqlUnsubscribe(sub), true)
  })
})
