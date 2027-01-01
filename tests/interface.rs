//! The rules that every tool server has: sections 3, 4, 5 and 6 of the common
//! interface. They need only an address and a secret. `TOOL_SERVER` can be the
//! file of any server that runs. Without it, one is started here.

#[path = "common/here.rs"]
mod here;
#[path = "common/http.rs"]
mod http;

use std::collections::BTreeSet;
use std::fs;
use std::sync::OnceLock;

use debug_sandbox_service::contexts::Limits;
use debug_sandbox_service::http::Patience;
use debug_sandbox_service::tools::table::{Answer, Tool, Toolbox};
use here::Here;
use http::{Client, new_id};
use serde_json::{Value, json};

const TOOLBOXES: &[Toolbox] = &[Toolbox {
    name: "trial",
    purpose: "Only for the tests",
    tools: &[Tool {
        name: "echo",
        description: "Gives back a text",
        arguments: || json!({ "text": { "type": "string", "description": "The text" } }),
        required: &["text"],
        runs: false,
        job: false,
        needs: &[],
        seconds: 1,
        call: |work| {
            Ok(Answer {
                text: work.arguments["text"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                notes: vec!["a note".into()],
            })
        },
    }],
}];

fn server() -> &'static Client {
    static SERVER: OnceLock<Client> = OnceLock::new();
    SERVER.get_or_init(|| {
        if let Some(file) = std::env::var_os("TOOL_SERVER") {
            return Client::from_file(&fs::read_to_string(file).expect("the file of the server"));
        }
        static HERE: OnceLock<Here> = OnceLock::new();
        let start = || Here::start(TOOLBOXES, Patience::default(), Limits::default());
        HERE.get_or_init(start).client.clone()
    })
}

/// A path for calls, of a tool that may not be there.
const CALL: &str = "/v1/tools/no_tool_has_this_name";

#[test]
fn the_secret_is_long_and_plain() {
    let secret = &server().secret;
    assert!(secret.len() >= 32 && secret.bytes().all(|byte| byte.is_ascii_alphanumeric()));
}

#[test]
fn it_listens_only_on_this_machine() {
    server().check_address();
}

#[test]
fn only_a_client_with_the_secret_may_use_it() {
    let server = server();
    let Client { port, secret } = server;
    let here = format!("Host: 127.0.0.1:{port}\r\n");
    let known = format!("Authorization: Bearer {secret}\r\n");
    let (unauthorized, forbidden) = ((401, "unauthorized"), (403, "forbidden_origin"));
    let last = if secret.ends_with('0') { '1' } else { '0' };
    let almost = &secret[..secret.len() - 1];
    for first in [
        "GET /v1/info",
        &format!("POST {CALL}"),
        "GET /nothing",
        "PUT /",
        "OPTIONS *",
    ] {
        for (headers, error) in [
            (here.clone(), unauthorized),
            (format!("{here}Authorization: Bearer x\r\n"), unauthorized),
            (format!("{here}Authorization: Bearer \r\n"), unauthorized),
            (format!("{here}Authorization: {secret}\r\n"), unauthorized),
            (
                format!("{here}Authorization: Basic {secret}\r\n"),
                unauthorized,
            ),
            (
                format!("{here}Authorization: Bearer {almost}\r\n"),
                unauthorized,
            ),
            (
                format!("{here}Authorization: Bearer {almost}{last}\r\n"),
                unauthorized,
            ),
            (
                format!("{here}Authorization: Bearer {secret}0\r\n"),
                unauthorized,
            ),
            (
                format!("{here}Authorization: Bearer x\r\n{known}"),
                unauthorized,
            ),
            (
                format!("{here}{known}Authorization: Bearer x\r\n"),
                unauthorized,
            ),
            (
                format!("{here}{known}Origin: https://example.com\r\n"),
                forbidden,
            ),
            (format!("{here}{known}Origin: null\r\n"), forbidden),
            (
                format!("{here}{known}Origin: http://127.0.0.1:{port}\r\n"),
                forbidden,
            ),
            (known.clone(), forbidden),
            (format!("Host: example.com:{port}\r\n{known}"), forbidden),
            (
                format!("Host: 127.0.0.1.example.com:{port}\r\n{known}"),
                forbidden,
            ),
            (format!("Host: 127.0.0.1\r\n{known}"), forbidden),
            (format!("Host: localhost\r\n{known}"), forbidden),
            (format!("Host: 127.0.0.1:1\r\n{known}"), forbidden),
            (format!("Host: example.com\r\n{here}{known}"), forbidden),
            (format!("{here}Host: example.com\r\n{known}"), forbidden),
        ] {
            let reply = server.send(first, &format!("{headers}Connection: close\r\n"), b"");
            let reply = reply.expect("an answer");
            assert_eq!(reply.error(), error, "{first}\n{headers}");
            assert!(!reply.head.contains("access-control"), "{}", reply.head);
        }
    }
    // The same works with nothing wrong in it.
    for host in ["127.0.0.1", "localhost", "LocalHost"] {
        let headers = format!("Host: {host}:{port}\r\n{known}Connection: close\r\n");
        let reply = server
            .send("GET /v1/info", &headers, b"")
            .expect("an answer");
        assert_eq!(reply.status, 200, "{host}");
    }
}

#[test]
fn a_host_in_the_first_line_is_no_way_around() {
    let server = server();
    let first = format!("GET http://example.com:{}/v1/info", server.port);
    let reply = server
        .send(&first, &server.headers(), b"")
        .expect("an answer");
    assert_ne!(reply.status, 200);
}

#[test]
fn many_wrong_secrets_lock_nobody_out() {
    let server = server();
    let stranger = Client {
        secret: "0".repeat(64),
        ..server.clone()
    };
    for _ in 0..200 {
        assert_eq!(stranger.get("/v1/info").error(), (401, "unauthorized"));
    }
    assert_eq!(server.get("/v1/info").status, 200);
}

#[test]
fn it_says_what_it_has() {
    let reply = server().get("/v1/info");
    assert_eq!(reply.status, 200);
    assert!(
        reply.head.contains("content-type: application/json"),
        "{}",
        reply.head
    );
    let info = reply.body;
    let is_name = |name: &str| {
        (1..=40).contains(&name.len())
            && name
                .bytes()
                .all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-'))
    };
    let is_plain = |value: &serde_json::Value, most: usize| {
        let text = value.as_str().unwrap_or_default();
        !text.trim().is_empty() && text.chars().count() <= most && !text.contains(char::is_control)
    };
    let list = |value: &serde_json::Value| value.as_array().expect("a list").clone();
    assert_eq!(info["interface"], 1);
    assert!(is_name(info["name"].as_str().expect("a name")));
    assert!(info["version"].is_string());
    assert!(matches!(
        info["context"],
        json!(null) | json!(true) | json!(false)
    ));
    assert!(list(&info["problems"]).len() <= 10);
    for problem in list(&info["problems"]) {
        assert!(is_plain(&problem, 200), "{problem}");
    }
    let mut boxes = BTreeSet::new();
    for toolbox in list(&info["boxes"]) {
        let name = toolbox["name"].as_str().expect("a name").to_owned();
        assert!(
            is_name(&name) && is_plain(&toolbox["purpose"], 200),
            "{name}"
        );
        assert!(boxes.insert(name), "twice: {toolbox}");
    }
    let tools = list(&info["tools"]);
    assert!(tools.len() <= 40);
    let mut names = BTreeSet::new();
    for tool in tools {
        let name = tool["name"].as_str().expect("a name").to_owned();
        assert!(is_name(&name) && names.insert(name.clone()), "{name}");
        assert!(
            boxes.contains(tool["box"].as_str().expect("a box")),
            "{name}"
        );
        assert!(is_plain(&tool["description"], 1000), "{name}");
        assert!(
            (1..=600).contains(&tool["seconds"].as_u64().expect("seconds")),
            "{name}"
        );
        let parameters = &tool["parameters"];
        assert_eq!(parameters["type"], "object", "{name}");
        let properties = parameters["properties"].as_object().expect("properties");
        assert!(!properties.contains_key("first_character"), "{name}");
        for (argument, property) in properties {
            let kind = property["type"].as_str().unwrap_or_default();
            let known = ["string", "integer", "number", "boolean", "array", "object"];
            let good = known.contains(&kind) && is_plain(&property["description"], 1000);
            assert!(good, "{name}: {argument}");
        }
        for argument in list(&parameters["required"]) {
            assert!(
                properties.contains_key(argument.as_str().expect("a name")),
                "{name}"
            );
        }
        let uses = tool["uses"].as_object().expect("uses");
        for field in uses.keys() {
            assert!(
                ["sends_to", "runs", "files", "returns"].contains(&field.as_str()),
                "{name}"
            );
        }
        let returns = uses["returns"].as_str().expect("returns");
        assert!(
            ["stranger", "public", "private"].contains(&returns),
            "{name}"
        );
        let sends = uses.contains_key("sends_to");
        assert!(!(sends && uses.contains_key("files")), "{name}");
        assert!(!(sends && uses.get("runs") == Some(&json!(true))), "{name}");
    }
}

#[test]
fn a_wrong_request_is_explained() {
    let server = server();
    let wrong = (400, "invalid_request");
    let mut good = json!({ "arguments": {} });
    if keeps_a_state() {
        good["context"] = new_id().into();
        good["request_id"] = new_id().into();
    }
    for (body, error) in [
        (String::new(), wrong),
        ("{no".into(), wrong),
        ("[]".into(), wrong),
        ("{}".into(), wrong),
        ("\u{0}".into(), wrong),
        (r#"{"arguments": []}"#.into(), wrong),
        (r#"{"arguments": null}"#.into(), wrong),
        (r#"{"arguments": {}, "more": 1}"#.into(), wrong),
        ("[".repeat(5_000), wrong),
        (good.to_string(), (404, "no_such_tool")),
    ] {
        let reply = server.post(CALL, &body);
        assert_eq!(reply.error(), error, "{body:.40}");
        let message = reply.body["error"]["message"].as_str().unwrap_or_default();
        assert!(
            !message.is_empty() && !message.contains("no_tool_has"),
            "{message}"
        );
    }
    assert_eq!(server.post(CALL, [0xff, 0xfe]).error(), wrong);
    assert_eq!(server.get("/nothing").status, 404);
    assert_eq!(server.get("/v1/info/").status, 404);
    assert_eq!(server.get(CALL).status, 405);
    assert_eq!(server.post("/v1/info", "").status, 405);
}

#[test]
fn a_huge_request_is_refused_with_an_answer() {
    // Over the 24 MB of this service, and the 68 MB of a file of 50 MB as text.
    let mut body = br#"{"arguments": {"text": ""#.to_vec();
    body.resize(80_000_000, b'x');
    assert_eq!(server().post(CALL, &body).error(), (413, "too_large"));
}

/// Whether section 7 holds for the server.
fn keeps_a_state() -> bool {
    server().get("/v1/info").body["context"] == true
}

#[test]
fn contexts_are_made_and_ended_as_often_as_one_asks() {
    if !keeps_a_state() {
        return;
    }
    let (server, context) = (server(), new_id());
    for _ in 0..2 {
        let made = server.make(&context);
        assert!(made.status == 200 && made.body.is_object(), "{made:?}");
    }
    // A call that it never heard of.
    assert_eq!(server.stop(&context, &new_id()).status, 200);
    for _ in 0..2 {
        let ended = server.delete(&context);
        assert!(ended.status == 200 && ended.body.is_object(), "{ended:?}");
    }
    let gone = (404, "no_such_context");
    assert_eq!(server.stop(&context, &new_id()).error(), gone);
    for tool in server.get("/v1/info").body["tools"]
        .as_array()
        .expect("a list")
    {
        let name = tool["name"].as_str().expect("a name");
        let reply = server.call(name, &context, &new_id(), &json!({}));
        assert_eq!(reply.error(), gone, "{name}");
    }
}

#[test]
fn a_wrong_request_about_a_context_is_explained() {
    if !keeps_a_state() {
        return;
    }
    let (server, id) = (server(), new_id());
    let wrong = (400, "invalid_request");
    let long = format!("{id}0");
    for name in ["x", "..", &id[1..], &long, &"g".repeat(32)] {
        assert_eq!(server.make(name).error(), wrong, "{name}");
        assert_eq!(server.delete(name).error(), wrong, "{name}");
        assert_eq!(server.stop(name, &id).error(), wrong, "{name}");
        assert_eq!(server.stop(&id, name).error(), wrong, "{name}");
    }
    let stop = format!("/v1/contexts/{id}/stop");
    let more = json!({ "request_id": id, "more": 1 });
    for body in [
        json!({}),
        json!([]),
        json!({ "request_id": 1 }),
        more,
        Value::Null,
    ] {
        assert_eq!(
            server.post(&stop, body.to_string()).error(),
            wrong,
            "{body}"
        );
    }
    assert_eq!(server.get(&stop).status, 405);
    assert_eq!(server.get(&format!("/v1/contexts/{id}")).status, 405);
}
