# JSONPlaceholder for Dekopon

A small [Dekopon](https://github.com/dekopon-agents/dekopon) plugin to try and to copy from. It gives an
agent `placeholder`, which reads and creates posts on
[JSONPlaceholder](https://jsonplaceholder.typicode.com), a public pretend API that needs no account and
saves nothing.

It shows a call over HTTP through the broker ([src/lib.rs](src/lib.rs)), a command with its help
([src/commands.rs](src/commands.rs)), reading and writing as two permissions, and tests that run the built
plugin in a real broker ([tests](tests)). To write your own, start with the
[guide](https://dekopon-agents.github.io/providers/).

## Try it offline

Once the first block has fetched the files, nothing leaves your machine. You need a Mac or Linux, Python 3.9
or newer, [`dekopon-brokerd` on your path](https://github.com/dekopon-agents/dekopon#install) and port 18087
free. Run the blocks in order, in one shell.

Get the plugin and the helper, which plays the gateway and the API.

```sh
git clone --depth 1 https://github.com/dekopon-agents/dekopon-provider-jsonplaceholder
demo=$(mktemp -d /tmp/placeholder.XXXXXXXX)
cp dekopon-provider-jsonplaceholder/examples/offline.py "$demo/"
cd "$demo"
base=https://github.com/dekopon-agents/dekopon-provider-jsonplaceholder/releases/latest/download
curl -fsSLO "$base/jsonplaceholder-provider.wasm"
curl -fsSLO "$base/jsonplaceholder-provider.wasm.sha256"
chmod go-w jsonplaceholder-provider.wasm
shasum -a 256 -c jsonplaceholder-provider.wasm.sha256
```

Write a broker that lets one pretend person read posts. `broker.yaml` says how far a command can go, and
`policy.cedar` who may run it. It trusts everything that runs as you, so keep it to this exercise.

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
```

Read a post, then try to create one. The first prints post 7. The second is refused, and no request is
sent, because nothing grants it yet.

```sh
python3 offline.py placeholder posts get --post-id 7
python3 offline.py placeholder posts create --user-id 1 --title hello --body "first post"
```

Grant it in both files and ask again. Now it prints the new post, with the number 101.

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

To call the real JSONPlaceholder from your own broker, add the plugin under `providers:` and copy the
`capabilities`, with `allowedHosts: [jsonplaceholder.typicode.com]` and without `allowPlaintextLoopback` and
`providerSettings`. Copy the last two permits with your own person in place of `fixture-user`.

## Change it

You need `rustup`, `jq` and the version of `wasm-tools` that the build asks for. In your checkout:

```sh
git clone --depth 1 https://github.com/dekopon-agents/provider-workflows ../provider-workflows
../provider-workflows/build.sh
DEKOPON_PROVIDER_COMPONENT="$PWD/jsonplaceholder-provider.wasm" cargo test --locked
```

Copy the new `jsonplaceholder-provider.wasm` into the exercise's directory to try it there.

Keep tests on mocks or loopback so they never depend on the public network.

Before releasing, confirm that explicit approval covers the exact version and say in the release notes that `jsonplaceholder.posts.create` is an external write even though the service saves nothing.

## What it leaves open

Creating a post is a write, though this API saves nothing: when the answer is lost or unreadable, the post
may have been made. Permit a write in your own plugin with the same care.

## Licence

[MIT](LICENSE-MIT) or [Apache 2.0](LICENSE-APACHE), as you choose.

Each release’s `jsonplaceholder-provider.cdx.json` is its third-party disclosure.

Report a security hole [privately, in the main repository](https://github.com/dekopon-agents/dekopon/security/advisories/new),
not in a public issue.
