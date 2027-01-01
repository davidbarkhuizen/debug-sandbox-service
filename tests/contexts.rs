//! Contexts and calls: section 7 of the common interface. A tool that counts
//! stands in for real work.

#[path = "common/here.rs"]
mod here;
#[path = "common/http.rs"]
mod http;

use std::collections::BTreeMap;
use std::io::Write;
use std::net::TcpStream;
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use debug_sandbox_service::contexts::{ANSWER, Limits};
use debug_sandbox_service::errors::Error;
use debug_sandbox_service::http::Patience;
use debug_sandbox_service::tools::arguments::{Argument, Kind};
use debug_sandbox_service::tools::table::{Answer, Tool, Toolbox, Work};
use here::Here;
use http::{Client, Reply, body, new_id, read};
use serde_json::{Value, json};

/// How often each call was carried out, by its `name`.
static DONE: Mutex<BTreeMap<String, u32>> = Mutex::new(BTreeMap::new());

fn done(name: &str) -> u32 {
    let done = DONE.lock().expect("no panic");
    done.get(name).copied().unwrap_or(0)
}

const TOOLBOXES: &[Toolbox] = &[Toolbox {
    name: "trial",
    purpose: "Only for the tests",
    tools: &[
        // Takes `ms`, or until it is stopped.
        tool("work", |work| {
            begin(work);
            work.stop.wait(time(work));
            Ok(files(work))
        }),
        Tool {
            job: true,
            ..tool("job", |work| {
                begin(work);
                work.stop.wait(time(work));
                match work.arguments.flag("panic") {
                    true => panic!("as it should"),
                    false => Ok(files(work)),
                }
            })
        },
        // Its answer does not fit between the service and a client that waits.
        tool("large", |work| {
            begin(work);
            Ok(Answer {
                text: "x".repeat(ANSWER - 1_000),
                ..Answer::default()
            })
        }),
        tool("deaf", |work| {
            begin(work);
            thread::sleep(time(work));
            Ok(files(work))
        }),
        tool("refuse", |work| {
            begin(work);
            Err(Error::new(422, "not_today", "ask tomorrow"))
        }),
        tool("panic", |work| {
            begin(work);
            panic!("as it should")
        }),
    ],
}];

const fn argument(name: &'static str, kind: Kind) -> Argument {
    Argument {
        name,
        description: "For a test",
        kind,
        required: false,
    }
}

const ARGUMENTS: &[Argument] = &[
    argument("name", Kind::Text(100)),
    argument("ms", Kind::Number(0, 1_000_000)),
    argument("more", Kind::Text(10_000)),
    argument("panic", Kind::Flag),
];

const fn tool(name: &'static str, call: fn(&mut Work) -> Result<Answer, Error>) -> Tool {
    Tool {
        name,
        description: "For a test",
        arguments: ARGUMENTS,
        runs: true,
        job: false,
        needs: &[],
        seconds: 60,
        call,
    }
}

fn begin(work: &mut Work) {
    let name = work.arguments.text("name").expect("a name");
    *DONE
        .lock()
        .expect("no panic")
        .entry(name.to_owned())
        .or_default() += 1;
    work.folder.write(name, b"x").expect("written");
}

fn time(work: &Work) -> Duration {
    Duration::from_millis(work.arguments.number("ms").unwrap_or(0))
}

/// Says how many files there are, which are as many as calls so far.
fn files(work: &Work) -> Answer {
    Answer {
        text: work.folder.names().count().to_string(),
        ..Answer::default()
    }
}

fn start() -> Here {
    start_with(Limits::default())
}

fn start_with(limits: Limits) -> Here {
    Here::start(TOOLBOXES, Patience::default(), limits)
}

const NOW: u64 = 0;
/// Longer than any test.
const LONG: u64 = 60_000;

fn arguments(name: &str, ms: u64) -> Value {
    json!({ "name": name, "ms": ms })
}

/// Sends a call, and does not wait.
fn send(client: &Client, tool: &str, body: &str) -> TcpStream {
    let mut stream = client.connect();
    let (head, length) = (client.headers(), body.len());
    write!(
        stream,
        "POST /v1/tools/{tool} HTTP/1.1\r\n{head}Content-Length: {length}\r\n\r\n{body}"
    )
    .expect("sent");
    stream
}

#[track_caller]
fn soon(what: &str, is_so: impl Fn() -> bool) {
    let start = Instant::now();
    while !is_so() {
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "not soon: {what}"
        );
        thread::sleep(Duration::from_millis(2));
    }
}

/// Sends a call, and waits until it runs.
fn run(here: &Here, tool: &str, context: &str, name: &str, ms: u64) -> TcpStream {
    let stream = send(
        &here.client,
        tool,
        &body(context, name, &arguments(name, ms)),
    );
    soon("it runs", || done(name) == 1);
    stream
}

fn good(reply: &Reply) -> &str {
    assert_eq!(reply.status, 200, "{reply:?}");
    reply.body["text"].as_str().expect("a text")
}

// In these tests, the name of a call is also its request_id.

#[test]
fn a_repeated_call_has_the_first_answer() {
    let here = start();
    let context = here.context();
    for (tool, status) in [("work", 200), ("refuse", 422), ("panic", 500)] {
        let name = new_id();
        let call = || {
            here.client
                .call(tool, &context, &name, &arguments(&name, NOW))
        };
        let first = call();
        assert_eq!(first.status, status);
        // Another call in between changes nothing.
        let between = new_id();
        let other = here
            .client
            .call("work", &context, &between, &arguments(&between, NOW));
        assert_eq!(other.status, 200);
        let again = call();
        assert_eq!((again.status, again.body), (first.status, first.body));
        assert_eq!(done(&name), 1);
    }
}

#[test]
fn a_repeated_call_waits_for_the_first() {
    let here = start();
    let context = here.context();
    let name = new_id();
    let first = run(&here, "work", &context, &name, 300);
    let again = here
        .client
        .call("work", &context, &name, &arguments(&name, 300));
    assert_eq!(good(&again), "1");
    assert_eq!(good(&read(first).expect("an answer")), "1");
    assert_eq!(done(&name), 1);
}

#[test]
fn a_call_goes_on_without_its_connection() {
    let here = start();
    let context = here.context();
    let name = new_id();
    drop(run(&here, "work", &context, &name, 300));
    // It still counts as running.
    let other = new_id();
    let busy = here
        .client
        .call("work", &context, &other, &arguments(&other, NOW));
    assert_eq!((busy.error(), done(&other)), ((429, "busy"), 0));
    let again = here
        .client
        .call("work", &context, &name, &arguments(&name, 300));
    assert_eq!((good(&again), done(&name)), ("1", 1));
}

#[test]
fn half_a_call_does_nothing() {
    let here = start();
    let context = here.context();
    let name = new_id();
    let whole = body(&context, &name, &arguments(&name, NOW));
    let mut stream = here.client.connect();
    let (head, length) = (here.client.headers(), whole.len());
    let half = &whole[..length - 1];
    write!(
        stream,
        "POST /v1/tools/work HTTP/1.1\r\n{head}Content-Length: {length}\r\n\r\n{half}"
    )
    .expect("sent");
    drop(stream);
    thread::sleep(Duration::from_millis(100));
    assert_eq!(done(&name), 0);
    assert_eq!(good(&here.client.post("/v1/tools/work", whole)), "1");
}

#[test]
fn one_request_id_is_for_one_call() {
    let here = start();
    let context = here.context();
    let (name, other) = (new_id(), new_id());
    let wrong = (400, "invalid_request");
    let running = run(&here, "work", &context, &name, 300);
    for _ in 0..2 {
        let with = |tool, arguments| here.client.call(tool, &context, &name, &arguments);
        assert_eq!(with("work", arguments(&other, 300)).error(), wrong);
        assert_eq!(with("deaf", arguments(&name, 300)).error(), wrong);
        // Once while it runs, and once when it is over.
        soon("it is over", || {
            with("work", arguments(&name, 300)).status == 200
        });
    }
    assert_eq!(read(running).expect("an answer").status, 200);
    assert_eq!((done(&name), done(&other)), (1, 0));
    // Each context has its own.
    let second = here.context();
    let reply = here
        .client
        .call("work", &second, &name, &arguments(&other, NOW));
    assert_eq!(good(&reply), "1");
}

#[test]
fn a_context_has_one_call_at_a_time_and_its_own_files() {
    let here = start();
    let (one, two) = (here.context(), here.context());
    let (first, second, third) = (new_id(), new_id(), new_id());
    let running = run(&here, "work", &one, &first, LONG);
    let busy = here
        .client
        .call("work", &one, &second, &arguments(&second, NOW));
    assert_eq!(busy.error(), (429, "busy"));
    let reply = here
        .client
        .call("work", &two, &third, &arguments(&third, NOW));
    assert_eq!(good(&reply), "1");
    assert_eq!(here.client.stop(&one, &first).status, 200);
    drop(running);
    // It was not carried out, so it may be sent again.
    let reply = here
        .client
        .call("work", &one, &second, &arguments(&second, NOW));
    assert_eq!((good(&reply), done(&second)), ("2", 1));
}

#[test]
fn nothing_is_done_without_a_context() {
    let here = start();
    let gone = (404, "no_such_context");
    let call = |here: &Here, context: &str, name: &str| {
        let reply = here
            .client
            .call("work", context, name, &arguments(name, NOW));
        let (status, code) = reply.error();
        (status, code.to_owned())
    };
    let gone = (gone.0, gone.1.to_owned());
    let name = new_id();
    assert_eq!(call(&here, &new_id(), &name), gone);
    assert_eq!(done(&name), 0);

    // After another start: a call that was carried out, and one that was not.
    let context = here.context();
    assert_eq!(call(&here, &context, &name).0, 200);
    drop(here);
    let here = start();
    assert_eq!(call(&here, &context, &name), gone);
    assert_eq!(call(&here, &context, &new_id()), gone);
    assert_eq!(done(&name), 1);
}

#[test]
fn a_context_is_made_once_and_ends_with_its_files() {
    let here = start();
    let (context, name) = (here.context(), new_id());
    assert_eq!(
        good(
            &here
                .client
                .call("work", &context, &name, &arguments(&name, NOW))
        ),
        "1"
    );
    // This changes nothing.
    assert_eq!(here.client.make(&context).status, 200);
    let next = new_id();
    assert_eq!(
        good(
            &here
                .client
                .call("work", &context, &next, &arguments(&next, NOW))
        ),
        "2"
    );
    assert_eq!(here.folders(), 1);
    assert_eq!(here.client.delete(&context).status, 200);
    assert_eq!(here.folders(), 0);
    assert_eq!(here.client.delete(&context).status, 200);
    let again = here
        .client
        .call("work", &context, &name, &arguments(&name, NOW));
    assert_eq!((again.error(), done(&name)), ((404, "no_such_context"), 1));
}

#[test]
fn a_call_can_be_stopped() {
    let here = start();
    let (context, name) = (here.context(), new_id());
    let running = run(&here, "work", &context, &name, LONG);
    let start = Instant::now();
    assert_eq!(here.client.stop(&context, &name).status, 200);
    assert!(start.elapsed() < Duration::from_secs(5));
    let stopped = (422, "stopped");
    assert_eq!(read(running).expect("an answer").error(), stopped);
    let again = here
        .client
        .call("work", &context, &name, &arguments(&name, LONG));
    assert_eq!((again.error(), done(&name)), (stopped, 1));
    // The context stays, with what was done until then.
    let next = new_id();
    let reply = here
        .client
        .call("work", &context, &next, &arguments(&next, NOW));
    assert_eq!(good(&reply), "2");
}

#[test]
fn a_stop_can_come_before_and_after_its_call() {
    let here = start();
    let (context, before, after) = (here.context(), new_id(), new_id());
    let call = |name: &str| {
        here.client
            .call("work", &context, name, &arguments(name, NOW))
    };
    assert_eq!(here.client.stop(&context, &before).status, 200);
    for _ in 0..2 {
        assert_eq!(call(&before).error(), (422, "stopped"));
    }
    assert_eq!(done(&before), 0);

    assert_eq!(good(&call(&after)), "1");
    assert_eq!(here.client.stop(&context, &after).status, 200);
    assert_eq!((good(&call(&after)), done(&after)), ("1", 1));

    // Another call goes on.
    let (running, other) = (new_id(), new_id());
    let stream = run(&here, "work", &context, &running, 300);
    assert_eq!(here.client.stop(&context, &other).status, 200);
    assert_eq!(good(&read(stream).expect("an answer")), "2");
}

#[test]
fn a_stop_does_not_wait_for_large_requests() {
    let here = start();
    let (context, name) = (here.context(), new_id());
    let running = run(&here, "work", &context, &name, LONG);
    // All that are read at once, and they never end.
    let slow: Vec<_> = (0..4)
        .map(|_| {
            let mut stream = here.client.connect();
            let head = here.client.headers();
            let first = "POST /v1/tools/work HTTP/1.1\r\n";
            write!(stream, "{first}{head}Content-Length: 1000\r\n\r\n{{").expect("sent");
            stream
        })
        .collect();
    thread::sleep(Duration::from_millis(200));
    let (other, late) = (here.context(), new_id());
    let waits = send(
        &here.client,
        "work",
        &body(&other, &late, &arguments(&late, NOW)),
    );

    let start = Instant::now();
    assert_eq!(here.client.stop(&context, &name).status, 200);
    assert_eq!(read(running).expect("an answer").error(), (422, "stopped"));
    assert_eq!(here.client.delete(&context).status, 200);
    let more = here.context();
    assert_eq!(here.client.delete(&more).status, 200);
    thread::sleep(Duration::from_millis(200));
    assert!(start.elapsed() < Duration::from_secs(10));
    // Or this shows nothing: another call still waits for a place.
    assert_eq!(done(&late), 0);
    drop(slow);
    assert_eq!(good(&read(waits).expect("an answer")), "1");
}

#[test]
fn a_request_without_arguments_is_small() {
    let here = start();
    let context = here.context();
    let large = " ".repeat(1_001);
    let stop = format!("/v1/contexts/{context}/stop");
    assert_eq!(here.client.post(&stop, &large).error(), (413, "too_large"));
    for method in ["PUT", "DELETE"] {
        let first = format!("{method} /v1/contexts/{context}");
        let reply = here
            .client
            .send(&first, &here.client.headers(), large.as_bytes());
        assert_eq!(reply.expect("an answer").error(), (413, "too_large"));
    }
    assert_eq!(here.client.stop(&context, &new_id()).status, 200);
}

#[test]
fn the_end_of_a_context_ends_its_call() {
    let here = start();
    let (context, name) = (here.context(), new_id());
    let running = run(&here, "work", &context, &name, LONG);
    assert_eq!(here.client.delete(&context).status, 200);
    assert_eq!(here.folders(), 0);
    assert_eq!(read(running).expect("an answer").error(), (422, "stopped"));
    let again = here
        .client
        .call("work", &context, &name, &arguments(&name, LONG));
    assert_eq!((again.error(), done(&name)), ((404, "no_such_context"), 1));
}

#[test]
fn a_call_that_does_not_end_is_named() {
    let here = start_with(Limits {
        ending: Duration::from_millis(100),
        ..Limits::default()
    });
    let (context, name) = (here.context(), new_id());
    let running = run(&here, "deaf", &context, &name, 800);
    let late = (504, "timeout");
    assert_eq!(here.client.stop(&context, &name).error(), late);
    let next = new_id();
    let busy = here
        .client
        .call("work", &context, &next, &arguments(&next, NOW));
    assert_eq!(busy.error(), (429, "busy"));
    // Its answer comes too late to count.
    assert_eq!(read(running).expect("an answer").error(), (422, "stopped"));

    let last = new_id();
    let _running = run(&here, "deaf", &context, &last, 800);
    assert_eq!(here.client.delete(&context).error(), late);
    assert_eq!(here.folders(), 1);
    soon("its files are deleted", || here.folders() == 0);
}

#[test]
fn calls_hold_only_so_much_together() {
    let here = start_with(Limits {
        requests: 10_000,
        ..Limits::default()
    });
    let contexts = [here.context(), here.context(), here.context()];
    let large = |name: &str| json!({ "name": name, "ms": LONG, "more": "x".repeat(6_000) });
    let busy = (429, "busy");
    let first = new_id();
    let order = body(&contexts[0], &first, &large(&first));
    let connection = send(&here.client, "work", &order);
    soon("it runs", || done(&first) == 1);
    // Its client is gone, and it counts all the same.
    drop(connection);
    let second = new_id();
    let other = || {
        here.client
            .call("work", &contexts[1], &second, &large(&second))
    };
    assert_eq!((other().error(), done(&second)), (busy, 0));
    // A small one has room, and one that is known already needs none.
    let small = new_id();
    let reply = here
        .client
        .call("work", &contexts[2], &small, &arguments(&small, NOW));
    assert_eq!(good(&reply), "1");
    let again = send(&here.client, "work", &order);
    thread::sleep(Duration::from_millis(100));
    assert_eq!(here.client.stop(&contexts[0], &first).status, 200);
    assert_eq!(read(again).expect("an answer").error(), (422, "stopped"));
    assert_eq!(done(&first), 1);

    // Now there is room, and it was not remembered as carried out.
    let client = here.client.clone();
    let (context, name) = (contexts[1].clone(), second.clone());
    let order = body(&context, &name, &large(&name));
    let running = send(&client, "work", &order);
    soon("it runs", || done(&second) == 1);
    // Also after a mistake of a tool, and at the end of a context.
    assert_eq!(client.delete(&context).status, 200);
    drop(running);
    for _ in 0..3 {
        let name = new_id();
        let reply = client.call("panic", &contexts[2], &name, &large(&name));
        assert_eq!(reply.error(), (500, "internal"));
    }
}

#[test]
fn there_are_only_so_many_contexts() {
    let here = start();
    let all: Vec<_> = (0..8).map(|_| here.context()).collect();
    let more = new_id();
    assert_eq!(here.client.make(&more).error(), (429, "busy"));
    assert_eq!(here.client.make(&all[0]).status, 200);
    assert_eq!(here.client.delete(&all[3]).status, 200);
    assert_eq!(here.client.make(&more).status, 200);
}

fn code(reply: &Reply) -> (u16, String) {
    let (status, code) = reply.error();
    (status, code.to_owned())
}

const SECOND: Duration = Duration::from_secs(1);

#[test]
fn an_old_context_makes_room() {
    let here = start();
    let room = Limits::default().room;
    let all: Vec<_> = (0..8).map(|_| here.context()).collect();
    let call = |context: &str| {
        let name = new_id();
        code(
            &here
                .client
                .call("work", context, &name, &arguments(&name, NOW)),
        )
    };
    let (good, gone) = ((200, String::new()), (404, "no_such_context".to_owned()));
    let name = new_id();
    let repeated = || {
        let call = arguments(&name, NOW);
        code(&here.client.call("work", &all[0], &name, &call))
    };
    assert_eq!(repeated(), good);
    here.clock.move_on(room / 2);
    // Each of these counts as using it: a call, also a repeated one, a stop, and
    // making it again.
    assert_eq!(repeated(), good);
    assert_eq!(here.client.stop(&all[1], &new_id()).status, 200);
    assert_eq!(here.client.make(&all[2]).status, 200);
    here.clock.move_on(room / 2 - SECOND);
    assert_eq!(here.client.make(&new_id()).error(), (429, "busy"));
    here.clock.move_on(SECOND);

    // Five are old now. One goes for each new one, and then there is no room.
    for _ in 0..5 {
        here.context();
    }
    soon("the old files are deleted", || here.folders() == 8);
    assert_eq!(here.client.make(&new_id()).error(), (429, "busy"));
    for old in &all[3..] {
        assert_eq!(call(old), gone);
    }
    for used in &all[..3] {
        assert_eq!(call(used), good);
    }
}

#[test]
fn the_oldest_goes_first_but_never_one_with_a_call() {
    let here = start_with(Limits {
        contexts: 3,
        ..Limits::default()
    });
    let hour = Duration::from_secs(3600);
    let (one, name) = (here.context(), new_id());
    let running = run(&here, "work", &one, &name, LONG);
    here.clock.move_on(SECOND);
    let two = here.context();
    here.clock.move_on(SECOND);
    let three = here.context();
    here.clock.move_on(hour);
    let (four, five) = (here.context(), new_id());
    let is_there = |context: &str| here.client.stop(context, &new_id()).status == 200;
    assert!(!is_there(&two) && is_there(&three) && is_there(&four));

    // If a call runs in each, none goes.
    let others = [&three, &four].map(|context| {
        let name = new_id();
        run(&here, "work", context, &name, LONG)
    });
    here.clock.move_on(hour);
    assert_eq!(here.client.make(&five).error(), (429, "busy"));
    // Its time counts from the end of the call.
    assert_eq!(here.client.stop(&one, &name).status, 200);
    assert_eq!(read(running).expect("an answer").error(), (422, "stopped"));
    assert_eq!(here.client.make(&five).error(), (429, "busy"));
    here.clock.move_on(hour);
    assert_eq!(here.client.make(&five).status, 200);
    assert!(!is_there(&one));
    drop(others);
}

#[test]
fn a_context_ends_if_nobody_uses_it() {
    let patience = Patience {
        old: Duration::from_millis(20),
        ..Patience::default()
    };
    let here = Here::start(TOOLBOXES, patience, Limits::default());
    let age = Limits::default().age;
    let (old, busy, name) = (here.context(), here.context(), new_id());
    let _running = run(&here, "work", &busy, &name, LONG);
    here.clock.move_on(age - SECOND);
    thread::sleep(Duration::from_millis(200));
    assert_eq!(here.folders(), 2);
    here.clock.move_on(SECOND);
    soon("it ends", || here.folders() == 1);
    assert_eq!(
        here.client.stop(&old, &new_id()).error(),
        (404, "no_such_context")
    );
    assert_eq!(here.client.stop(&busy, &new_id()).status, 200);
}

#[test]
fn only_so_many_jobs_run_at_once() {
    let here = start();
    let all: Vec<_> = (0..4).map(|_| (here.context(), new_id())).collect();
    let _running: Vec<_> = all
        .iter()
        .map(|(context, name)| run(&here, "job", context, name, LONG))
        .collect();
    let (context, name) = (here.context(), new_id());
    let job = || {
        here.client
            .call("job", &context, &name, &arguments(&name, NOW))
    };
    assert_eq!((job().error(), done(&name)), ((429, "busy"), 0));
    // What starts no sandbox goes on.
    let other = new_id();
    let reply = here
        .client
        .call("work", &context, &other, &arguments(&other, NOW));
    assert_eq!(good(&reply), "1");
    // One ends, and its place is free, also after a mistake.
    assert_eq!(here.client.stop(&all[0].0, &all[0].1).status, 200);
    for _ in 0..3 {
        let name = new_id();
        let arguments = json!({ "name": name, "panic": true });
        let reply = here.client.call("job", &context, &name, &arguments);
        assert_eq!(reply.error(), (500, "internal"));
    }
    assert_eq!(job().status, 200);
}

#[test]
fn answers_that_nobody_takes_are_few() {
    let patience = Patience {
        body: Duration::from_millis(500),
        ..Patience::default()
    };
    let here = Here::start(TOOLBOXES, patience, Limits::default());
    let (context, name) = (here.context(), new_id());
    let whole = body(&context, &name, &arguments(&name, NOW));
    let mut waiting = vec![run(&here, "large", &context, &name, NOW)];
    waiting.extend((1..16).map(|_| send(&here.client, "large", &whole)));
    thread::sleep(Duration::from_millis(300));
    let (other, next) = (here.context(), new_id());
    let call = || {
        here.client
            .call("work", &other, &next, &arguments(&next, NOW))
    };
    let busy = call();
    assert_eq!((busy.error(), done(&next)), ((429, "busy"), 0));
    let message = busy.body.to_string();
    assert!(message.contains("do not take their answers"), "{message}");
    // All but calls goes on.
    assert_eq!(here.client.get("/v1/info").status, 200);
    assert_eq!(here.client.stop(&context, &new_id()).status, 200);

    // One client is gone. A repeat still finds the answer, and all of it.
    drop(waiting.pop());
    let again = here.client.post("/v1/tools/large", &whole);
    assert_eq!((good(&again).len(), done(&name)), (ANSWER - 1_000, 1));
    assert_eq!(call().status, 200);
    // One that was slow has its answer too.
    let slow = read(waiting.remove(0)).expect("an answer");
    assert_eq!(good(&slow).len(), ANSWER - 1_000);
}

#[test]
fn the_end_of_the_service_ends_all() {
    let mut here = start();
    let names = [new_id(), new_id()];
    let running = names.clone().map(|name| {
        let context = here.context();
        run(&here, "work", &context, &name, LONG)
    });
    let start = Instant::now();
    here.stop();
    assert!(start.elapsed() < Duration::from_secs(5));
    for stream in running {
        assert_eq!(read(stream).expect("an answer").error(), (422, "stopped"));
    }
    let left = std::fs::read_dir(here.parent.path()).expect("a folder");
    assert_eq!(left.count(), 0);
    let port = here.client.port;
    assert!(
        TcpStream::connect(("127.0.0.1", port)).is_err(),
        "still open"
    );
}

/// Numbers that look random, and are the same each time.
struct Dice(u64);

impl Dice {
    fn below(&mut self, limit: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % limit
    }
}

#[test]
fn no_call_is_done_twice_however_connections_break() {
    let here = start();
    let here = &here;
    let count = |seed: u64| {
        let mut dice = Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let context = here.context();
        let (mut cut_while_running, mut stopped) = (0, 0);
        for _ in 0..250 {
            let name = new_id();
            let call = arguments(&name, dice.below(4));
            let whole = body(&context, &name, &call);
            let (head, length) = (here.client.headers(), whole.len());
            let whole = format!(
                "POST /v1/tools/work HTTP/1.1\r\n{head}Content-Length: {length}\r\n\r\n{whole}"
            );
            for _ in 0..dice.below(4) {
                let mut stream = here.client.connect();
                // Often all of it.
                let part = (dice.below(2 * whole.len() as u64) as usize).min(whole.len());
                stream.write_all(&whole.as_bytes()[..part]).expect("sent");
                thread::sleep(Duration::from_micros(dice.below(5_000)));
            }
            cut_while_running += done(&name);
            let is_stopped = dice.below(5) == 0;
            if is_stopped {
                assert_eq!(here.client.stop(&context, &name).status, 200);
            }
            let first = here.client.call("work", &context, &name, &call);
            let again = here.client.call("work", &context, &name, &call);
            assert_eq!(
                (again.status, &again.body),
                (first.status, &first.body),
                "{seed}"
            );
            if first.status == 200 {
                assert_eq!(done(&name), 1, "{seed}");
            } else {
                assert!(is_stopped, "{seed}: {first:?}");
                assert_eq!(first.error(), (422, "stopped"));
                assert!(done(&name) <= 1, "{seed}");
                stopped += 1;
            }
        }
        // Or this shows nothing.
        assert!(
            cut_while_running > 50 && stopped > 5,
            "{cut_while_running} {stopped}"
        );
    };
    thread::scope(|scope| {
        for seed in 1..=4 {
            scope.spawn(move || count(seed));
        }
    });
}
