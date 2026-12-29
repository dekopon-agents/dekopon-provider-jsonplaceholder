# JSONPlaceholder provider for Dekopon

A narrow WebAssembly component that reads and creates bounded JSONPlaceholder posts through the broker-owned `dekopon:http/client@1.1.0` interface.

Start with [a read-only offline broker](#read-a-post-offline) to fetch post 7 and see create refused.

## Authority and behavior

The provider preserves two separate typed capabilities:

- `jsonplaceholder.posts.get`: low-risk `read-only` GET of post IDs 1–100.
- `jsonplaceholder.posts.create`: medium-risk `external-write` POST. JSONPlaceholder returns a synthetic record and does **not** persist it, but the call remains an external effect and may have executed even if response validation fails.

The guest has no transport, credentials, WASI, filesystem, sockets, environment, subprocess, or generic request escape hatch. It imports the broker HTTP client, stdio streams, and owner settings (`dekopon:http/client@1.1.0`, `dekopon:stdio/streams@0.1.0`, `dekopon:settings/config@0.1.0`), and exports `dekopon:provider/provider@0.4.0`. Requests default to `https://jsonplaceholder.typicode.com`. Only the owner can override the base URL. Broker constraints must independently grant the exact effective authority and method.

GET sends `/posts/{postId}` with `Accept: application/json`. Create sends `/posts` with `Accept` and `Content-Type: application/json` and a body containing only `userId`, `title`, and `body`. Input and response byte limits, status mappings, echoed create fields, and transport-error redaction are enforced in the guest.

## The `placeholder` command word

```
placeholder posts get --post-id 7
placeholder posts create --user-id 1 --title "hello" --body "first post"
placeholder posts create --user-id 1 --title "hello" --body -   # reads piped input only after create authorization
placeholder --help                                               # rendered by the guest, at exit 0
```

The tree is the capability ID with the provider prefix swapped for the word: `placeholder posts get` proposes `jsonplaceholder.posts.get`. Each flag is the kebab-case of the wire field it fills, so `--post-id` is `postId`. `--help`, `--version`, and every usage error are rendered inside the component and authorize nothing. A well-formed argv becomes a *proposal* carrying exactly the input a direct invocation sends, and goes through the same broker constraints and Cedar policy. ID ranges and byte limits are checked by the same invoke path, so `--post-id 0` parses and is then refused as `invalid-input` before any HTTP. `--body -` proposes only the `body: "-"` and `stdinPiped: true` markers; no piped bytes enter the proposal or audit record. Once create is authorized, invoke reads at most 4097 bytes from broker stdio, rejects bodies over 4096 bytes, and then sends HTTP. Direct invoke and the word share validation. Successful invocations write exactly one JSON line to stdout; failures write stderr and return a nonzero status. A GET-only grant does not authorize create.

`endpoint` inputs and `--endpoint` flags are rejected on both verbs. The owner sets `providerSettings.jsonplaceholder.baseUrl` to change the API origin or add a path prefix.

```console
$ placeholder --help
Read and create JSONPlaceholder posts

Usage: placeholder <COMMAND>

Commands:
  posts  Read and create posts
  help   Print this message or the help of the given subcommand(s)

Options:
  -h, --help     Print help
  -V, --version  Print version

$ placeholder posts get --help
Get one post by ID

Usage: placeholder posts get --post-id <ID>

Options:
      --post-id <ID>    The post to read, 1 to 100
  -h, --help            Print help

$ placeholder posts create --help
Create one post; JSONPlaceholder echoes it back and does not persist it

Usage: placeholder posts create --user-id <ID> --title <TEXT> --body <TEXT>

Options:
      --user-id <ID>    The author, 1 to 10
      --title <TEXT>    The title, up to 256 UTF-8 bytes
      --body <TEXT>     The body, up to 4096 UTF-8 bytes. `-` reads the piped value
  -h, --help            Print help
```

## Broker configuration

### Read a post offline

Run these blocks in order from the repository root in a Unix shell. With the
[fixture helper](examples/offline.py), `placeholder posts get --post-id 7`
returns post 7 from loopback. No account, secret, gateway service or release is needed.

Use Python 3.9+, the [build tools](#build-and-inspect) and a free loopback port
18087. This example was checked with component 0.7.1 and `dekopon-brokerd` 0.183.0.
On a fresh machine, put the broker on PATH with
`cargo +1.100.1 install --locked dekopon-brokerd --version 0.183.0` and cache the
provider dependencies with `cargo fetch --locked` before going offline.

Build the component and enter a private scratch directory.

```sh
cargo build --offline --locked --release --target wasm32-unknown-unknown
demo=$(mktemp -d /tmp/placeholder.XXXXXXXX)
wasm-tools component new target/wasm32-unknown-unknown/release/dekopon_jsonplaceholder_provider.wasm \
  -o "$demo/jsonplaceholder-provider.wasm"
cp examples/offline.py "$demo/"
cd "$demo"
```

This temporary broker maps your Unix UID to a fixture gateway that can attest
only the synthetic subject below. The helper supplies that subject and agent
`demo` on each command. Keep this identity mapping local to the exercise.

```sh
cat >broker.yaml <<EOF
apiVersion: dekopon.dev/brokerd/v1alpha1
socketPath: broker.sock
providers: [jsonplaceholder-provider.wasm]
identities:
  - uid: $(id -u)
    principal: fixture-gateway
    attestor: { namespaces: ["drn:fauxlack:user:fixture:udemo"] }
principals:
  fixture-user:
    subjects: ["drn:fauxlack:user:fixture:udemo"]
policiesPath: policy.cedar
providerSettings:
  jsonplaceholder:
    baseUrl: http://127.0.0.1:18087/fixture
capabilities:
  jsonplaceholder:
    constraints:
      timeoutMs: 5000
      http:
        allowedHosts: ["127.0.0.1:18087"]
        allowPlaintextLoopback: true
        maxRequests: 1
        maxRequestBytes: 8192
        maxResponseBytes: 65536
    capabilities:
      jsonplaceholder.posts.get:
        constraints:
          http: { allowedMethods: [GET] }
EOF

cat >policy.cedar <<'EOF'
@id("prompt-demo")
permit(
  principal == Dekopon::Principal::"fixture-user",
  action == Dekopon::Action::"agent.prompt",
  resource == Dekopon::Agent::"demo"
) when { context.via == "fixture-gateway" };

@id("read-post")
permit(
  principal == Dekopon::Principal::"fixture-user",
  action == Dekopon::Action::"jsonplaceholder.posts.get",
  resource == Dekopon::Provider::"jsonplaceholder"
);
EOF

chmod 600 broker.yaml policy.cedar jsonplaceholder-provider.wasm
dekopon-brokerd check --materialized broker.yaml
python3 offline.py placeholder posts get --post-id 7
```

The check ends in `ok`. The helper starts and stops the broker and fixture for
each command. Expect one `GET /fixture/posts/7` (200) and this stdout line.

```json
{"post":{"body":"mock body","id":7,"title":"mock title","userId":2}}
```

Try creating a post before adding write access.

```sh
python3 offline.py placeholder posts create --user-id 1 --title hello --body "first post"
```

The broker refuses the command with status 127 and no HTTP request.

```text
dekopon-shell: placeholder: jsonplaceholder.posts.create isn't granted in this chat. Granted here: jsonplaceholder.posts.get. `placeholder --help` shows command syntax.
```

### Optionally allow one POST per create

Append both entries once in the same scratch directory. The YAML adds a sibling
of `jsonplaceholder.posts.get` under `capabilities.jsonplaceholder.capabilities`.
Each action has its own method and inherits the same host, timeout and byte
limits. The broker reads effect and risk from the component manifest.

```sh
cat >>broker.yaml <<'EOF'
      jsonplaceholder.posts.create:
        constraints:
          http: { allowedMethods: [POST] }
EOF

cat >>policy.cedar <<'EOF'

@id("create-post")
permit(
  principal == Dekopon::Principal::"fixture-user",
  action == Dekopon::Action::"jsonplaceholder.posts.create",
  resource == Dekopon::Provider::"jsonplaceholder"
);
EOF

dekopon-brokerd check --materialized broker.yaml
python3 offline.py placeholder posts create --user-id 1 --title hello --body "first post"
```

Expect `ok`, one `POST /fixture/posts` (201) and the synthetic echo below.
The fixture checks the three request fields and stores nothing.

```json
{"post":{"body":"first post","id":101,"title":"hello","userId":1}}
```

### Match the destination

The fixture override puts the prefix in `providerSettings.jsonplaceholder.baseUrl`
and only the exact host and port in `allowedHosts`. A trailing slash is trimmed
before the provider appends `/posts/7` or `/posts`. Plaintext loopback also requires
`allowPlaintextLoopback: true`.

For the default HTTPS service, omit the `providerSettings` block (or set
`jsonplaceholder: {}` inside it) and replace the two destination lines under
`capabilities.jsonplaceholder.constraints.http` together. Keep the limits and
per-action methods above. This configuration targets the public service, so
leave it out of the offline exercise.

```yaml
allowedHosts: [jsonplaceholder.typicode.com]
allowPlaintextLoopback: false
```

The SDK rejects userinfo, query, fragment, whitespace, missing or non-HTTP(S)
schemes, non-string values and unknown settings keys before any request.
Settings grant no HTTP authority or credential destinations.

The provider needs no secrets. Paths, queries, headers, bodies, transport errors, inputs, and outputs must not be copied into audit records; the broker may record sanitized method, authority, status, and byte-count metadata.

## Build and inspect

The SDK owns WIT bindings; this repository has no WIT mirror or manual wit-bindgen dependency. From a nested worktree use the actual sibling `provider-workflows/build.sh` checkout path instead of the relative path below. The provider pins `dekopon-provider-sdk = 0.106.0` and the real-component testkit `dekopon-provider-sdk-testkit = 0.106.0`. The deterministic build requires Rust 1.98.1 (`rustc 1.98.1 (48a229cea 2026-09-01)`) and `wasm-tools 1.264.0`.

```console
../provider-workflows/build.sh
```

The output is `jsonplaceholder-provider.wasm` plus its `.sha256`. The decoded component exports `dekopon:provider/provider@0.4.0`, imports `dekopon:http/client@1.1.0`, `dekopon:stdio/streams@0.1.0`, and `dekopon:settings/config@0.1.0`, and imports no WASI. An empty Wasmtime linker intentionally rejects it; execution requires the broker.

## Acceptance

The cassette in `tests/cassettes/jsonplaceholder/0001-GET-posts-7.json` is an authored synthetic cassette v1 fixture derived from the existing scripted GET test, not a recording from the service. Its replay asserts the exact prefixed URI, absent query, method, Accept header, absence of guest Authorization, request count, and projected output.

Tests use injected native responses or literal loopback listeners only. They never contact the public JSONPlaceholder service.

```console
cargo fmt --all --check
cargo check --locked --workspace --all-targets --all-features
cargo check --locked --target wasm32-unknown-unknown
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo clippy --locked --package dekopon-jsonplaceholder-provider --lib --target wasm32-unknown-unknown -- -D warnings
cargo deny --all-features check bans licenses sources advisories
../provider-workflows/build.sh
core=target/wasm32-unknown-unknown/release/dekopon_jsonplaceholder_provider.wasm
test -s "$core"
wasm-tools validate "$core"
wasm-tools validate jsonplaceholder-provider.wasm
tmp=$(mktemp -d)
wasm-tools component wit jsonplaceholder-provider.wasm >"$tmp/component.wit"
grep -E '^[[:space:]]*import ' "$tmp/component.wit" | sed -E 's/^[[:space:]]*import ([^;]+);.*/\1/' >"$tmp/component-imports.txt"
if wasmtime run --invoke 'describe()' jsonplaceholder-provider.wasm >/dev/null 2>"$tmp/refusal.err"; then
  echo 'error: component instantiated under an empty linker' >&2; exit 1
fi
grep -F -f "$tmp/component-imports.txt" "$tmp/refusal.err" >/dev/null
rm -r "$tmp"
DEKOPON_PROVIDER_COMPONENT=$PWD/jsonplaceholder-provider.wasm cargo test --locked --workspace
RUSTDOCFLAGS='-D warnings' cargo doc --locked --workspace --all-features --no-deps
```

`DEKOPON_PROVIDER_COMPONENT` must point at the built component; the broker-host tests panic without it. The shared `ci / validate` workflow in `dekopon-agents/provider-workflows` also generates a CycloneDX SBOM and verifies the release asset layout. The core Wasm must validate independently of the component. With pinned Wasmtime 48.0.2, the raw empty-linker smoke must refuse to instantiate the component and name a declared import. The second-build reproducibility comparison is currently paused.

## Release

Each version is released only by the tag workflow after explicit human authorization. See [RELEASE.md](RELEASE.md). Actions creates exactly `jsonplaceholder-provider.wasm` and `jsonplaceholder-provider.wasm.sha256`, provenance and CycloneDX attestations, a non-latest GitHub release, and one `ghcr.io/dekopon-agents/provider-jsonplaceholder:<version>` OCI manifest with one `application/wasm` layer. Do not create a remote, tag, release, or package by hand.

Licensed under MIT OR Apache-2.0. See the license files. The SBOM asset generated by the release workflow is the third-party disclosure; there is no `THIRD_PARTY_NOTICES.md` in the repository.
