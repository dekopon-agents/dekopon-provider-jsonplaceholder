//! Broker-mediated component acceptance against literal loopback listeners only.
//! No test resolves or contacts a public hostname.

use std::{
    io::{self, Read, Write},
    net::TcpListener,
    os::{fd::OwnedFd, unix::net::UnixStream},
    path::PathBuf,
    thread,
    time::Duration,
};

use dekopon_broker_host::Streams;
use dekopon_broker_host::{
    BrokerHostError, BrokerHostLimits, BrokerHostOptions, BrokerProviderRegistry,
    asset::AssetInputs,
};
use dekopon_capability::{
    AuthorizedInvocation, ExecutionConstraints, HttpConstraints, ProposedInvocation,
    broker::AuthorizationGate,
};
use dekopon_core::Actor;
use dekopon_provider_sdk::CommandRunOutcome;
use serde_json::{Value, json};

/// A W3C trace identifier: 16 non-zero bytes rendered as 32 lowercase hex digits.
const TRACE_ID: &str = "4bf92f3577b34da6a3ce929d0e0e4736";
const POLICY_DIGEST: &str = "bcf1ebd46512aa132820924a3a219e4b4ffd1e57dead39dcdc76b45fa6008f9e";

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn component() -> TestResult<PathBuf> {
    std::env::var_os("DEKOPON_PROVIDER_COMPONENT")
        .map(PathBuf::from)
        .ok_or_else(|| "DEKOPON_PROVIDER_COMPONENT must point at the built component".into())
}

fn owner_settings(base_url: &str) -> TestResult<BrokerHostOptions> {
    Ok(BrokerHostOptions {
        provider_settings: std::sync::Arc::new(std::collections::BTreeMap::from([(
            "jsonplaceholder".parse()?,
            json!({"baseUrl": base_url}).to_string(),
        )])),
        ..BrokerHostOptions::default()
    })
}

fn authorized(
    id: &str,
    capability: &str,
    input: Value,
    constraints: ExecutionConstraints,
) -> TestResult<AuthorizedInvocation> {
    let proposal = ProposedInvocation::new(
        id.parse()?,
        capability.parse()?,
        Actor::Agent {
            agent: "jsonplaceholder-test".parse()?,
        },
        TRACE_ID.parse()?,
        input,
    );
    Ok(AuthorizationGate::new().authorize(
        proposal,
        "jsonplaceholder".parse()?,
        format!("decision-{id}"),
        "broker-test".parse()?,
        POLICY_DIGEST.to_owned(),
        constraints,
    )?)
}

fn streams() -> io::Result<(AssetInputs, UnixStream)> {
    let (stdout, peer) = UnixStream::pair()?;
    Ok((
        AssetInputs {
            streams: Some(Streams {
                stdin: None,
                stdout: OwnedFd::from(stdout),
            }),
            ..AssetInputs::default()
        },
        peer,
    ))
}

fn profile(authority: &str, method: &str) -> ExecutionConstraints {
    ExecutionConstraints {
        timeout_ms: 5_000,
        http: Some(HttpConstraints {
            allowed_hosts: vec![authority.to_owned()],
            allowed_methods: vec![method.to_owned()],
            max_requests: 1,
            max_request_bytes: 8_192,
            max_response_bytes: 65_536,
            // Plaintext is test-only and independently restricted to the exact loopback socket.
            allow_plaintext_loopback: true,
            propagate_trace: false,
            signed_download: None,
            request_templates: vec![],
        }),
        asset: None,
        storage: None,
        secret_use: None,
    }
}

type Server = thread::JoinHandle<io::Result<Vec<u8>>>;

fn mock_http(status: &str, body: Value) -> TestResult<(String, Server)> {
    let response = response(status, body)?;
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let address = listener.local_addr()?;
    let handle = thread::Builder::new().spawn(move || {
        let (mut stream, _) = listener.accept()?;
        stream.set_read_timeout(Some(Duration::from_secs(5)))?;
        let mut request = Vec::new();
        let mut buffer = [0_u8; 1024];
        loop {
            let read = stream.read(&mut buffer)?;
            if read == 0 {
                return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
            }
            request.extend_from_slice(&buffer[..read]);
            if let Some(headers_end) = request
                .windows(4)
                .position(|window| window == b"\r\n\r\n")
                .map(|offset| offset + 4)
            {
                let headers = String::from_utf8_lossy(&request[..headers_end]);
                let content_length = headers
                    .lines()
                    .filter_map(|line| line.split_once(':'))
                    .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                    .map(|(_, value)| value.trim().parse::<usize>())
                    .transpose()
                    .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?
                    .unwrap_or(0);
                if request.len() - headers_end >= content_length {
                    break;
                }
            }
        }
        stream.write_all(&response)?;
        stream.flush()?;
        Ok(request)
    })?;
    Ok((address.to_string(), handle))
}

fn response(status: &str, body: Value) -> serde_json::Result<Vec<u8>> {
    let body = serde_json::to_vec(&body)?;
    let mut wire = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )
    .into_bytes();
    wire.extend(body);
    Ok(wire)
}

#[test]
fn fixture_rejects_invalid_lengths_and_truncated_bodies() -> TestResult {
    for (length, expected) in [
        ("invalid", io::ErrorKind::InvalidData),
        ("2", io::ErrorKind::UnexpectedEof),
    ] {
        let (authority, server) = mock_http("200 OK", json!({}))?;
        let mut client = std::net::TcpStream::connect(authority)?;
        write!(
            client,
            "POST / HTTP/1.1\r\nContent-Length: {length}\r\n\r\nx"
        )?;
        client.shutdown(std::net::Shutdown::Write)?;
        let error = server
            .join()
            .expect("fixture exits")
            .expect_err("bad request");
        assert_eq!(error.kind(), expected);
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn broker_loads_exact_separated_manifest_with_the_placeholder_command_word() -> TestResult {
    let registry = BrokerProviderRegistry::load([component()?], BrokerHostLimits::default())
        .await
        .expect("broker linker loads HTTP provider");
    assert_eq!(registry.command_words(), ["placeholder"]);
    let manifest = registry.manifests().next().expect("one manifest");
    assert_eq!(manifest.id.as_str(), "jsonplaceholder");
    assert_eq!(manifest.capabilities.len(), 2);
    assert_eq!(
        manifest.capabilities[0].id.as_str(),
        "jsonplaceholder.posts.get"
    );
    assert_eq!(
        manifest.capabilities[1].id.as_str(),
        "jsonplaceholder.posts.create"
    );
    Ok(())
}

/// The shipped component's `run-command` export, through the broker host: a well-formed argv is a
/// proposal and nothing more, and a usage error is rendered text that authorizes nothing.
#[tokio::test(flavor = "multi_thread")]
async fn placeholder_word_proposes_or_renders_through_the_run_command_export() -> TestResult {
    let registry = BrokerProviderRegistry::load([component()?], BrokerHostLimits::default())
        .await
        .expect("broker linker loads HTTP provider");
    let argv = |words: &[&str]| {
        words
            .iter()
            .map(|word| (*word).to_owned())
            .collect::<Vec<_>>()
    };

    let outcome = registry
        .run_command(
            "placeholder",
            &argv(&[
                "posts",
                "create",
                "--user-id",
                "3",
                "--title",
                "t",
                "--body",
                "-",
            ]),
            true,
        )
        .await
        .expect("run-command answers");
    let CommandRunOutcome::Proposed {
        capability, input, ..
    } = outcome
    else {
        panic!("expected a proposal, got {outcome:?}");
    };
    assert_eq!(capability.as_str(), "jsonplaceholder.posts.create");
    assert_eq!(
        input,
        json!({"userId": 3, "title": "t", "body": "-", "stdinPiped": true})
    );

    let outcome = registry
        .run_command("placeholder", &argv(&["posts", "get"]), false)
        .await
        .expect("run-command answers");
    let CommandRunOutcome::Rendered {
        stdout,
        stderr,
        status,
    } = outcome
    else {
        panic!("expected rendered usage, got {outcome:?}");
    };
    assert_eq!(status, 2);
    assert!(stdout.is_empty(), "{stdout}");
    assert!(
        stderr.contains("Usage: placeholder posts get --post-id <ID>"),
        "{stderr}"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn exact_get_grant_executes_one_bounded_request_and_records_authority() -> TestResult {
    let (authority, server) = mock_http(
        "200 OK",
        json!({"userId": 2, "id": 7, "title": "mock", "body": "body"}),
    )?;
    let registry = BrokerProviderRegistry::load_with_options(
        [component()?],
        BrokerHostLimits::default(),
        None,
        &owner_settings(&format!("http://{authority}/fixture"))?,
    )
    .await
    .expect("broker loads component");
    let (assets, mut stdout) = streams()?;
    let output = registry
        .invoke(
            authorized(
                "get-success",
                "jsonplaceholder.posts.get",
                json!({"postId": 7}),
                profile(&authority, "GET"),
            )?,
            None,
            assets,
        )
        .await
        .expect("exact read grant executes");
    let mut line = String::new();
    stdout.read_to_string(&mut line).expect("read JSON stdout");
    assert_eq!(
        serde_json::from_str::<Value>(&line).unwrap()["post"]["id"],
        7
    );
    assert!(line.ends_with('\n'));
    assert_eq!(output.capability.as_str(), "jsonplaceholder.posts.get");
    assert_eq!(output.http_calls.len(), 1);
    assert_eq!(output.http_calls[0].authority, authority);
    assert_eq!(output.http_calls[0].method, "GET");
    assert_eq!(output.http_calls[0].status, Some(200));
    assert!(!output.http_calls[0].credential_injected);
    let wire = server.join().expect("fixture exits")?;
    assert!(wire.starts_with(b"GET /fixture/posts/7 HTTP/1.1\r\n"));
    assert!(
        !String::from_utf8_lossy(&wire)
            .to_ascii_lowercase()
            .contains("authorization:")
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn create_requires_an_independent_post_grant_and_sends_exact_json() -> TestResult {
    let (authority, server) = mock_http(
        "201 Created",
        json!({"userId": 3, "id": 101, "title": "created", "body": "payload"}),
    )?;
    let registry = BrokerProviderRegistry::load_with_options(
        [component()?],
        BrokerHostLimits::default(),
        None,
        &owner_settings(&format!("http://{authority}/fixture"))?,
    )
    .await
    .expect("broker loads component");

    let denied = registry
        .invoke(
            authorized(
                "post-denied-by-read",
                "jsonplaceholder.posts.create",
                json!({
                    "userId": 3, "title": "created", "body": "payload"
                }),
                profile(&authority, "GET"),
            )?,
            None,
            AssetInputs::default(),
        )
        .await
        .expect_err("read grant never implies write");
    assert!(matches!(
        denied.error.as_ref(),
        BrokerHostError::HostCallRejected {
            reason: dekopon_broker_host::HostCallRejection::Http(
                dekopon_broker_host::PolicyViolation::Denied
            ),
            ..
        }
    ));
    assert!(denied.http_calls.is_empty());

    let (assets, mut stdout) = streams()?;
    let output = registry
        .invoke(
            authorized(
                "post-success",
                "jsonplaceholder.posts.create",
                json!({
                    "userId": 3, "title": "created", "body": "payload"
                }),
                profile(&authority, "POST"),
            )?,
            None,
            assets,
        )
        .await
        .expect("write grant executes");
    let mut line = String::new();
    stdout.read_to_string(&mut line).expect("read JSON stdout");
    assert_eq!(
        serde_json::from_str::<Value>(&line).unwrap()["post"]["id"],
        101
    );
    assert_eq!(output.capability.as_str(), "jsonplaceholder.posts.create");
    assert_eq!(output.http_calls[0].method, "POST");
    assert_eq!(output.http_calls[0].authority, authority);
    let wire = server.join().expect("fixture exits")?;
    assert!(wire.starts_with(b"POST /fixture/posts HTTP/1.1\r\n"));
    let body = wire
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .map(|offset| &wire[offset + 4..])
        .expect("request has headers");
    assert_eq!(
        serde_json::from_slice::<Value>(body).expect("JSON request"),
        json!({"userId": 3, "title": "created", "body": "payload"})
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn post_effect_response_failure_is_reported_as_potentially_executed() -> TestResult {
    let (authority, server) = mock_http(
        "201 Created",
        json!({"userId": 9, "id": 101, "title": "wrong", "body": "wrong"}),
    )?;
    let registry = BrokerProviderRegistry::load_with_options(
        [component()?],
        BrokerHostLimits::default(),
        None,
        &owner_settings(&format!("http://{authority}/fixture"))?,
    )
    .await
    .expect("broker loads component");
    let failure = registry
        .invoke(
            authorized(
                "post-invalid-response",
                "jsonplaceholder.posts.create",
                json!({
                    "userId": 3, "title": "created", "body": "payload"
                }),
                profile(&authority, "POST"),
            )?,
            None,
            AssetInputs::default(),
        )
        .await
        .expect_err("invalid post-effect response fails");
    assert!(matches!(
        failure.error.as_ref(),
        BrokerHostError::ProviderFailure { status: 1, stderr, .. } if stderr.contains("invalid post")
    ));
    assert_eq!(failure.http_calls.len(), 1);
    assert_eq!(failure.http_calls[0].status, Some(201));
    assert!(
        server
            .join()
            .expect("fixture exits")?
            .starts_with(b"POST /fixture/posts")
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn bounded_response_runs_under_committed_fuel_and_memory_ceilings() -> TestResult {
    const FUEL: u64 = 64_000_000;
    const MEMORY: usize = 16 * 1024 * 1024;
    let (authority, server) = mock_http(
        "200 OK",
        json!({
            "userId": 10,
            "id": 100,
            "title": "t".repeat(4 * 1024),
            "body": "b".repeat(16 * 1024)
        }),
    )?;
    let registry = BrokerProviderRegistry::load_with_options(
        [component()?],
        BrokerHostLimits {
            fuel: FUEL,
            max_memory_bytes: MEMORY,
            ..BrokerHostLimits::default()
        },
        None,
        &owner_settings(&format!("http://{authority}/fixture"))?,
    )
    .await
    .expect("component describes under fixed resources");
    let (assets, mut stdout) = streams()?;
    let reader = thread::spawn(move || {
        let mut line = String::new();
        stdout.read_to_string(&mut line).expect("read JSON stdout");
        line
    });
    let output = registry
        .invoke(
            authorized(
                "bounded-response",
                "jsonplaceholder.posts.get",
                json!({"postId": 100}),
                profile(&authority, "GET"),
            )?,
            None,
            assets,
        )
        .await
        .expect("maximum valid post fits fixed resources");
    let line = reader.join().expect("reader exits");
    assert_eq!(
        serde_json::from_str::<Value>(&line).unwrap()["post"]["id"],
        100
    );
    assert_eq!(output.capability.as_str(), "jsonplaceholder.posts.get");
    assert_eq!(output.http_calls.len(), 1);
    server.join().expect("fixture exits")?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn wrong_authority_and_plaintext_policy_fail_before_network() -> TestResult {
    let registry = BrokerProviderRegistry::load_with_options(
        [component()?],
        BrokerHostLimits::default(),
        None,
        &owner_settings("http://127.0.0.1:9")?,
    )
    .await
    .expect("broker loads component");
    let mut plaintext_denied = profile("127.0.0.1:9", "GET");
    plaintext_denied
        .http
        .as_mut()
        .unwrap()
        .allow_plaintext_loopback = false;
    for (id, constraints) in [
        ("plaintext-denied", plaintext_denied),
        ("wrong-authority", profile("127.0.0.1:10", "GET")),
        ("wrong-method", profile("127.0.0.1:9", "POST")),
        ("missing-http", ExecutionConstraints::default()),
    ] {
        let failure = registry
            .invoke(
                authorized(
                    id,
                    "jsonplaceholder.posts.get",
                    json!({"postId": 1}),
                    constraints,
                )?,
                None,
                AssetInputs::default(),
            )
            .await
            .expect_err("grant mismatch fails closed");
        assert!(matches!(
            failure.error.as_ref(),
            BrokerHostError::HostCallRejected { .. }
        ));
        assert!(failure.http_calls.is_empty());
    }
    Ok(())
}
