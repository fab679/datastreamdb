# CLI reference

Five binaries ship in `target/release` after
`cargo build --release -p datastreamdb-server`. Dumps below are the literal
`--help` output at 0.3.0.

For flag tables with commentary, see the [operations guide](../guides/operations.md).

## datastreamdb

Supervisor: single-process dev cluster, version, and ACL management.

```text
DataStreamDB supervisor

Usage: datastreamdb <COMMAND>

Commands:
  dev      Run a single-process dev cluster (zero + alpha on loopback)
  version  Print the version
  acl      Manage ACL users, groups, and rules (Go `dgraph acl`)
  help     Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

`datastreamdb dev` is the fastest local start: one process serves zero and
alpha on the loopback defaults, equivalent to the two-terminal
[quickstart](../get-started/quickstart.md).

```text
Run a single-process dev cluster (zero + alpha on loopback)

Usage: datastreamdb dev [OPTIONS]

Options:
      --data-dir <DATA_DIR>      Base directory for zero/alpha state (`:memory:` for RAM only) [default: dev-data]
      --zero-grpc <ZERO_GRPC>    Zero gRPC address [default: 127.0.0.1:5080]
      --zero-http <ZERO_HTTP>    Zero HTTP address [default: 127.0.0.1:6080]
      --alpha-grpc <ALPHA_GRPC>  Alpha gRPC address [default: 127.0.0.1:7080]
      --alpha-http <ALPHA_HTTP>  Alpha HTTP address [default: 127.0.0.1:8080]
  -h, --help                     Print help
```

```text
Manage ACL users, groups, and rules (Go `dgraph acl`)

Usage: datastreamdb acl [OPTIONS] <COMMAND>

Commands:
  add   Add a user or group
  del   Delete a user or group
  mod   Modify a user (password/groups) or a group's rule
  info  Show a user or group
  help  Print this message or the help of the given subcommand(s)

Options:
  -a, --alpha <ALPHA>
          Alpha gRPC address [default: 127.0.0.1:7080]
      --guardian-creds <GUARDIAN_CREDS>
          Guardian login (`user=...;password=...;namespace=...`) [default: ""]
  -h, --help
          Print help
```

## zero

Cluster coordination: membership, leases, tablets.

```text
Cluster coordination: membership, leases, tablets

Usage: zero [OPTIONS]

Options:
      --my <MY>                      This zero's advertised address (ip:grpc-port) [default: 127.0.0.1:5080]
  -w, --wal <WAL>                    WAL directory for the zero group log [default: zw]
      --http <HTTP>                  HTTP address [default: 127.0.0.1:6080]
      --grpc <GRPC>                  gRPC address [default: 127.0.0.1:5080]
      --bootstrap                    Bootstrap a fresh zero group instead of joining one
      --join <JOIN>                  Peer zero gRPC addrs to join through (with `--no-bootstrap`)
      --replicas <REPLICAS>          Alpha replicas wanted per group (Connect placement) [default: 1]
      --heartbeat-ms <HEARTBEAT_MS>  Raft heartbeat interval in milliseconds [default: 100]
      --election-ms <ELECTION_MS>    Raft election timeout range in milliseconds [default: 1000,2000]
  -h, --help                         Print help
```

!!! note "`--bootstrap` is off unless passed"
    The flag takes no value: present means bootstrap a fresh group, absent
    means join. There is no `--no-bootstrap` flag despite the `--join` hint;
    leaving `--bootstrap` off is the join mode.

## alpha

Serve graph queries and mutations.

```text
Serve graph queries and mutations

Usage: alpha [OPTIONS]

Options:
      --my <MY>
          This alpha's advertised address (ip:grpc-port)

          [default: 127.0.0.1:7080]

      --zero <ZERO>
          Zero address(es), comma-separated

          [default: 127.0.0.1:5080]

  -p, --postings <POSTINGS>
          Posting directory (`:memory:` for the memory backend)

          [default: p]

  -w, --wal <WAL>
          WAL directory for the group log

          [default: w]

      --http <HTTP>
          HTTP address

          [default: 127.0.0.1:8080]

      --grpc <GRPC>
          gRPC address for every service

          [default: 127.0.0.1:7080]

      --group <GROUP>
          Raft group to serve (0 asks zero to place us)

          [default: 0]

      --bootstrap
          Bootstrap a fresh group instead of joining one

      --mutations <MUTATIONS>
          Mutation handling mode

          Possible values:
          - allow:    Allow all mutations
          - disallow: Reject all mutations
          - strict:   Allow only mutations touching known predicates

          [default: allow]

      --cache-mb <CACHE_MB>
          Cache size in MiB shared by posting caches

          [default: 1024]

      --heartbeat-ms <HEARTBEAT_MS>
          Raft heartbeat interval in milliseconds

          [default: 100]

      --election-ms <ELECTION_MS>
          Raft election timeout range in milliseconds

          [default: 1000,2000]

      --acl <ACL>
          ACL superflag (`secret-file=...; access-ttl=6h; refresh-ttl=30d; jwt-alg=HS256`); empty disables ACL

          [default: ""]

      --audit <AUDIT>
          Audit superflag (`output=...; days=10; size=100`); empty output disables auditing

          [default: ""]

      --encryption-key-file <ENCRYPTION_KEY_FILE>
          Encryption key file (16/24/32 raw bytes) for backups/exports; absent leaves them plaintext (Go `--encryption-key-file`)

      --cdc <CDC>
          CDC superflag (`file=...`; empty disables CDC, like Go's empty `--cdc`)

          [default: ""]

  -h, --help
          Print help (see a summary with '-h')
```

## bulk

Load RDF/JSON files into a fresh database.

```text
Load RDF/JSON files into a fresh database

Usage: bulk [OPTIONS] <FILES>...

Arguments:
  <FILES>...  RDF or JSON source files (plain, `.gz`, or encrypted + `.gz`)

Options:
  -s, --schema <SCHEMA>
          Explicit schema file (skips inference)
      --data-dir <DATA_DIR>
          Target database directory (`:memory:` for ephemeral) [default: p]
  -b, --batch <BATCH>
          N-Quads per committed batch [default: 1000]
      --encryption-key-file <ENCRYPTION_KEY_FILE>
          Encryption key file for encrypted inputs (Go parity)
  -h, --help
          Print help
```

## live

Stream RDF/JSON files into an engine.

```text
Stream RDF/JSON files into an engine

Usage: live [OPTIONS] <FILES>...

Arguments:
  <FILES>...  RDF or JSON source files (plain, `.gz`, or encrypted + `.gz`)

Options:
  -s, --schema <SCHEMA>
          Schema file installed before loading
      --data-dir <DATA_DIR>
          Target database directory (`:memory:` for ephemeral) [default: p]
  -b, --batch <BATCH>
          N-Quads per committed batch [default: 1000]
  -a, --alpha <ALPHA>
          Remote alpha address (reserved; remote mode is not implemented) [default: ""]
      --encryption-key-file <ENCRYPTION_KEY_FILE>
          Encryption key file for encrypted inputs (Go parity)
  -h, --help
          Print help
```
