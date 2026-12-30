//! Reading what a request gives: its JSON body and its query.

use std::str::FromStr;

use axum::Json;
use axum::body::Bytes;
use axum::extract::RawQuery;
use axum::extract::rejection::JsonRejection;
use axum::http::StatusCode;
use percent_encoding::percent_decode_str;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value, json};

use super::{Refusal, error};

/// A JSON body, or 422 saying what's wrong with it.
pub(super) fn body<T>(body: Result<Json<T>, JsonRejection>) -> Result<T, Refusal> {
    body.map(|Json(body)| body).map_err(|e| error(StatusCode::UNPROCESSABLE_ENTITY, &e.body_text()))
}

/// The changes a JSON object asks for: 400 if one of them is no such change, 422 if it's no object.
pub(super) fn changes<T: DeserializeOwned>(given: Result<Json<Map<String, Value>>, JsonRejection>) -> Result<T, Refusal> {
    serde_json::from_value(body(given)?.into()).map_err(|e| error(StatusCode::BAD_REQUEST, &e.to_string()))
}

/// A field given, even as null, which a type with no null refuses.
pub(crate) fn given<'de, T: Deserialize<'de>, D: Deserializer<'de>>(field: D) -> Result<Option<T>, D::Error> {
    T::deserialize(field).map(Some)
}

/// A JSON body that can be left out, for {}: 422 if it isn't as it should be.
pub(super) fn optional<T: DeserializeOwned>(body: &Bytes) -> Result<T, Refusal> {
    let read = if body.trim_ascii().is_empty() { serde_json::from_value(json!({})) } else { serde_json::from_slice(body) };
    read.map_err(|e| error(StatusCode::UNPROCESSABLE_ENTITY, &e.to_string()))
}

/// The value of [name] in [query], if it's there.
pub(super) fn text(query: &RawQuery, name: &str) -> Option<String> {
    let decoded = |text: &str| percent_decode_str(&text.replace('+', " ")).decode_utf8_lossy().into_owned();
    query.0.as_deref()?.split('&').map(|pair| pair.split_once('=').unwrap_or((pair, ""))).find(|(key, _)| decoded(key) == name).map(|(_, value)| decoded(value))
}

/// The value of [name] in [query], if it's there, or 400 if it's not one there can be.
pub(super) fn value<T: FromStr>(query: &RawQuery, name: &str) -> Result<Option<T>, Refusal> {
    let read = |text: String| text.parse().map_err(|_| error(StatusCode::BAD_REQUEST, &format!("{name} can't be {text:?}")));
    text(query, name).map(read).transpose()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_query_is_decoded_and_its_values_checked() {
        let query = RawQuery(Some("path=%2Fa+b%2Fc.json&limit=3&all=yes".into()));

        assert_eq!((text(&query, "path").as_deref(), text(&query, "offset")), (Some("/a b/c.json"), None));
        assert_eq!(value::<u32>(&query, "limit").ok(), Some(Some(3)));
        assert!(value::<bool>(&query, "all").is_err());
        assert_eq!(text(&RawQuery(None), "path"), None);
    }
}
