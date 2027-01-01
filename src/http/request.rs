//! Reading what a client sends, with limits for size and time.

use http_body_util::BodyExt;
use hyper::body::Incoming;
use serde_json::{Map, Value};

use crate::errors::Error;

/// The most bytes of a request.
pub const LARGEST: usize = 24_000_000;

/// The most bytes that are still read of one that is too large, and thrown away.
/// If the service closed the connection at once, the client would only see that,
/// and not the answer.
const THROWN_AWAY: usize = 150_000_000;

/// The most values in a request. Each takes much more memory than the 2 bytes
/// that it can have as text.
const VALUES: usize = 10_000;

/// Reads the whole body.
pub async fn read(mut body: Incoming) -> Result<Vec<u8>, Error> {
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
        } else if size > LARGEST {
            whole = Vec::new();
        } else {
            whole.extend_from_slice(&piece);
        }
    }
    if size > LARGEST {
        let message = format!("a request can have at most {LARGEST} bytes");
        return Err(Error::new(413, "too_large", message));
    }
    Ok(whole)
}

/// The arguments in the body of a call.
pub fn arguments(body: &[u8]) -> Result<Map<String, Value>, Error> {
    if values(body) > VALUES {
        let message = format!("a request can have at most {VALUES} values");
        return Err(Error::new(413, "too_large", message));
    }
    // What is wrong with it is not repeated, as that would be the client's text.
    let wrong = || Error::invalid("the body has to be a JSON object with an object \"arguments\"");
    let mut body: Map<String, Value> = serde_json::from_slice(body).map_err(|_| wrong())?;
    // The address of the user, for which this service has no use.
    body.remove("email");
    match (body.remove("arguments"), body.is_empty()) {
        (Some(Value::Object(arguments)), true) => Ok(arguments),
        (Some(_), false) => Err(Error::invalid(
            "the body has a field that this service does not know",
        )),
        _ => Err(wrong()),
    }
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
        let code = |body: &str| arguments(body.as_bytes()).map_err(|error| error.code);
        assert_eq!(code(r#"{"arguments": {}}"#), Ok(Map::new()));
        assert_eq!(code(r#"{"arguments": {}, "email": 1}"#), Ok(Map::new()));
        for body in [
            "",
            "{",
            "[]",
            "{}",
            r#"{"arguments": []}"#,
            r#"{"arguments": {}, "more": 1}"#,
            r#"{"arguments": {}} x"#,
        ] {
            assert_eq!(code(body), Err("invalid_request"), "{body}");
        }
        let many = format!(r#"{{"arguments": [{}1]}}"#, "1,".repeat(VALUES));
        assert_eq!(code(&many), Err("too_large"));
    }
}
