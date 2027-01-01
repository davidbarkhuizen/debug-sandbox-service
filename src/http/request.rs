//! Reading what a client sends, with limits for size and time.

use http_body_util::BodyExt;
use hyper::body::Incoming;
use serde_json::{Map, Value};

use crate::calls::{self, Id};
use crate::errors::Error;

/// The most bytes of a request.
pub const LARGEST: usize = 24_000_000;

/// The same for requests without arguments, as they name a call at most.
pub const SMALL: usize = 1_000;

/// The most bytes that are still read of one that is too large, and thrown away.
/// If the service closed the connection at once, the client would only see that,
/// and not the answer.
const THROWN_AWAY: usize = 150_000_000;

/// The most values in a request. Each takes much more memory than the 2 bytes
/// that it can have as text.
const VALUES: usize = 10_000;

/// Reads the whole body, of at most `largest` bytes.
pub async fn read(mut body: Incoming, largest: usize) -> Result<Vec<u8>, Error> {
    let mut whole = Vec::new();
    let mut size = 0;
    while let Some(frame) = body.frame().await {
        let frame = frame.map_err(|_| Error::invalid("the request did not arrive whole"))?;
        let Ok(piece) = frame.into_data() else {
            continue;
        };
        size += piece.len();
        if size > THROWN_AWAY {
            break;
        } else if size > largest {
            whole = Vec::new();
        } else {
            whole.extend_from_slice(&piece);
        }
    }
    if size > largest {
        let message = format!("such a request can have at most {largest} bytes");
        return Err(Error::new(413, "too_large", message));
    }
    Ok(whole)
}

/// What the body of a call says.
#[derive(Debug, PartialEq)]
pub struct Call {
    pub arguments: Map<String, Value>,
    pub context: Id,
    pub request: Id,
}

pub fn call(body: &[u8]) -> Result<Call, Error> {
    let mut body = object(body)?;
    // The address of the user, for which this service has no use.
    body.remove("email");
    let Some(Value::Object(arguments)) = body.remove("arguments") else {
        return Err(Error::invalid("the body needs an object \"arguments\""));
    };
    let call = Call {
        arguments,
        context: take_id(&mut body, "context")?,
        request: take_id(&mut body, "request_id")?,
    };
    nothing_else(&body)?;
    Ok(call)
}

/// The call that is to be stopped.
pub fn stop(body: &[u8]) -> Result<Id, Error> {
    let mut body = object(body)?;
    let request = take_id(&mut body, "request_id")?;
    nothing_else(&body)?;
    Ok(request)
}

/// For requests that say all in their first line.
pub fn empty(body: &[u8]) -> Result<(), Error> {
    if body.is_empty() {
        return Ok(());
    }
    nothing_else(&object(body)?)
}

fn object(body: &[u8]) -> Result<Map<String, Value>, Error> {
    if values(body) > VALUES {
        let message = format!("a request can have at most {VALUES} values");
        return Err(Error::new(413, "too_large", message));
    }
    // What is wrong with it is not repeated, as that would be the client's text.
    serde_json::from_slice(body).map_err(|_| Error::invalid("the body has to be a JSON object"))
}

fn take_id(body: &mut Map<String, Value>, name: &str) -> Result<Id, Error> {
    let id = body.remove(name);
    let id = id.as_ref().and_then(Value::as_str).and_then(calls::id);
    id.ok_or_else(|| Error::invalid(format!("{name} has to be 32 hexadecimal digits")))
}

fn nothing_else(body: &Map<String, Value>) -> Result<(), Error> {
    if body.is_empty() {
        return Ok(());
    }
    let message = "the body has a field that this service does not know";
    Err(Error::invalid(message))
}

/// At least how many values a JSON text has, without making any: each begins
/// after one of these signs, or is the first.
fn values(json: &[u8]) -> usize {
    let (mut count, mut in_text, mut escaped) = (1, false, false);
    for byte in json {
        match byte {
            _ if escaped => escaped = false,
            b'\\' if in_text => escaped = true,
            b'"' => in_text = !in_text,
            b',' | b'[' | b'{' if !in_text => count += 1,
            _ => {}
        }
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_counted_and_texts_are_not() {
        for (json, count) in [
            (r#"{"a": 1}"#, 2),
            ("[1, 2, 3]", 4),
            (r#"{"source": "a, b, [c], {d}"}"#, 2),
            (r#"{"source": "\", [\\", "b": [1, 2]}"#, 5),
        ] {
            assert_eq!(values(json.as_bytes()), count, "{json}");
        }
    }

    #[test]
    fn only_known_fields_are_taken() {
        let ids = format!(r#""context": "{0}1", "request_id": "{0}2""#, "0".repeat(31));
        let code = |body: &str| call(body.as_bytes()).map_err(|error| error.code);
        let good = Call {
            arguments: Map::new(),
            context: 1,
            request: 2,
        };
        assert_eq!(code(&format!(r#"{{"arguments": {{}}, {ids}}}"#)), Ok(good));
        let with_address = format!(r#"{{"arguments": {{}}, {ids}, "email": 1}}"#);
        assert!(code(&with_address).is_ok());
        for body in [
            String::new(),
            "{".into(),
            "[]".into(),
            "{}".into(),
            format!("{{{ids}}}"),
            format!(r#"{{"arguments": [], {ids}}}"#),
            format!(r#"{{"arguments": {{}}, {ids}, "more": 1}}"#),
            format!(r#"{{"arguments": {{}}, {ids}}} x"#),
            r#"{"arguments": {}}"#.into(),
            r#"{"arguments": {}, "context": 1, "request_id": 2}"#.into(),
        ] {
            assert_eq!(code(&body), Err("invalid_request"), "{body}");
        }
        let many = format!(r#"{{"arguments": [{}1]}}"#, "1,".repeat(VALUES));
        assert_eq!(code(&many), Err("too_large"));
    }

    #[test]
    fn small_requests_have_nothing_more_either() {
        let id = "0".repeat(32);
        assert_eq!(
            stop(format!(r#"{{"request_id": "{id}"}}"#).as_bytes()),
            Ok(0)
        );
        assert!(stop(format!(r#"{{"request_id": "{id}", "x": 1}}"#).as_bytes()).is_err());
        assert!(stop(b"").is_err());
        assert!(empty(b"").is_ok() && empty(b"{}").is_ok());
        assert!(empty(b"{\"x\": 1}").is_err() && empty(b"x").is_err());
    }
}
