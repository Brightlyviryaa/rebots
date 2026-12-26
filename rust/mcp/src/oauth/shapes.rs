//! What the servers of a sign-in must answer. Mirrors `shared/auth.js` of
//! `@modelcontextprotocol/sdk`.

use rakazo_core::failure::Failure;
use rakazo_core::js;
use serde_json::Value;
use url::Url;

use super::material::Fields;
use crate::message::invalid;

#[derive(Clone, Copy)]
enum Is {
    Text,
    Texts,
    Flag,
    Number,
    Address,
    /// An address that runs nothing when a browser opens it.
    Safe,
    SafeOrEmpty,
    Safes,
    Anything,
}

type Field = (&'static str, Is);

const RESOURCE: (&[Field], &[Field]) = (
    &[("resource", Is::Address)],
    &[
        ("authorization_servers", Is::Safes),
        ("jwks_uri", Is::Address),
        ("scopes_supported", Is::Texts),
        ("bearer_methods_supported", Is::Texts),
        ("resource_signing_alg_values_supported", Is::Texts),
        ("resource_name", Is::Text),
        ("resource_documentation", Is::Text),
        ("resource_policy_uri", Is::Address),
        ("resource_tos_uri", Is::Address),
        ("tls_client_certificate_bound_access_tokens", Is::Flag),
        ("authorization_details_types_supported", Is::Texts),
        ("dpop_signing_alg_values_supported", Is::Texts),
        ("dpop_bound_access_tokens_required", Is::Flag),
    ],
);

const ISSUER: (&[Field], &[Field]) = (
    &[
        ("issuer", Is::Text),
        ("authorization_endpoint", Is::Safe),
        ("token_endpoint", Is::Safe),
        ("response_types_supported", Is::Texts),
    ],
    &[
        ("registration_endpoint", Is::Safe),
        ("scopes_supported", Is::Texts),
        ("response_modes_supported", Is::Texts),
        ("grant_types_supported", Is::Texts),
        ("token_endpoint_auth_methods_supported", Is::Texts),
        (
            "token_endpoint_auth_signing_alg_values_supported",
            Is::Texts,
        ),
        ("service_documentation", Is::Safe),
        ("revocation_endpoint", Is::Safe),
        ("revocation_endpoint_auth_methods_supported", Is::Texts),
        (
            "revocation_endpoint_auth_signing_alg_values_supported",
            Is::Texts,
        ),
        ("introspection_endpoint", Is::Text),
        ("introspection_endpoint_auth_methods_supported", Is::Texts),
        (
            "introspection_endpoint_auth_signing_alg_values_supported",
            Is::Texts,
        ),
        ("code_challenge_methods_supported", Is::Texts),
        ("client_id_metadata_document_supported", Is::Flag),
    ],
);

const OPENID: (&[Field], &[Field]) = (
    &[
        ("issuer", Is::Text),
        ("authorization_endpoint", Is::Safe),
        ("token_endpoint", Is::Safe),
        ("jwks_uri", Is::Safe),
        ("response_types_supported", Is::Texts),
        ("subject_types_supported", Is::Texts),
        ("id_token_signing_alg_values_supported", Is::Texts),
    ],
    &[
        ("userinfo_endpoint", Is::Safe),
        ("registration_endpoint", Is::Safe),
        ("scopes_supported", Is::Texts),
        ("response_modes_supported", Is::Texts),
        ("grant_types_supported", Is::Texts),
        ("acr_values_supported", Is::Texts),
        ("id_token_encryption_alg_values_supported", Is::Texts),
        ("id_token_encryption_enc_values_supported", Is::Texts),
        ("userinfo_signing_alg_values_supported", Is::Texts),
        ("userinfo_encryption_alg_values_supported", Is::Texts),
        ("userinfo_encryption_enc_values_supported", Is::Texts),
        ("request_object_signing_alg_values_supported", Is::Texts),
        ("request_object_encryption_alg_values_supported", Is::Texts),
        ("request_object_encryption_enc_values_supported", Is::Texts),
        ("token_endpoint_auth_methods_supported", Is::Texts),
        (
            "token_endpoint_auth_signing_alg_values_supported",
            Is::Texts,
        ),
        ("display_values_supported", Is::Texts),
        ("claim_types_supported", Is::Texts),
        ("claims_supported", Is::Texts),
        ("service_documentation", Is::Text),
        ("claims_locales_supported", Is::Texts),
        ("ui_locales_supported", Is::Texts),
        ("claims_parameter_supported", Is::Flag),
        ("request_parameter_supported", Is::Flag),
        ("request_uri_parameter_supported", Is::Flag),
        ("require_request_uri_registration", Is::Flag),
        ("op_policy_uri", Is::Safe),
        ("op_tos_uri", Is::Safe),
        ("client_id_metadata_document_supported", Is::Flag),
        ("code_challenge_methods_supported", Is::Texts),
    ],
);

const CLIENT: (&[Field], &[Field]) = (
    &[("redirect_uris", Is::Safes), ("client_id", Is::Text)],
    &[
        ("token_endpoint_auth_method", Is::Text),
        ("grant_types", Is::Texts),
        ("response_types", Is::Texts),
        ("client_name", Is::Text),
        ("client_uri", Is::Safe),
        ("logo_uri", Is::SafeOrEmpty),
        ("scope", Is::Text),
        ("contacts", Is::Texts),
        ("tos_uri", Is::SafeOrEmpty),
        ("policy_uri", Is::Text),
        ("jwks_uri", Is::Safe),
        ("jwks", Is::Anything),
        ("software_id", Is::Text),
        ("software_version", Is::Text),
        ("software_statement", Is::Text),
        ("client_secret", Is::Text),
        ("client_id_issued_at", Is::Number),
        ("client_secret_expires_at", Is::Number),
    ],
);

/// An address as it is kept: without the space around it and the line ends that nobody reads.
fn address(value: &Value, is_safe: bool) -> Option<Value> {
    let text = js::trim(value.as_str()?);
    let url = Url::parse(text).ok()?;
    if is_safe && matches!(url.scheme(), "javascript" | "data" | "vbscript") {
        return None;
    }
    Some(text.replace(['\t', '\n', '\r'], "").into())
}

impl Is {
    /// The value as it is kept, or `None` where it is not one of these.
    fn read(self, value: Value) -> Option<Value> {
        let fits = match self {
            Self::Text => value.is_string(),
            Self::Texts => value
                .as_array()
                .is_some_and(|list| list.iter().all(Value::is_string)),
            Self::Flag => value.is_boolean(),
            Self::Number => value.is_number(),
            Self::Anything => true,
            Self::SafeOrEmpty if value == "" => true,
            Self::Address => return address(&value, false),
            Self::Safe | Self::SafeOrEmpty => return address(&value, true),
            Self::Safes => {
                let list = value.as_array()?.iter();
                let list = list.map(|value| address(value, true));
                return list.collect::<Option<Vec<_>>>().map(Value::Array);
            }
        };
        fits.then_some(value)
    }

    fn name(self) -> &'static str {
        match self {
            Self::Text => "expected string",
            Self::Texts => "expected array of strings",
            Self::Flag => "expected boolean",
            Self::Number => "expected number",
            Self::Address | Self::Safe | Self::SafeOrEmpty => "expected URL",
            Self::Safes => "expected array of URLs",
            Self::Anything => "expected value",
        }
    }
}

fn fields(value: Value, place: &str) -> Result<Fields, Failure> {
    match value {
        Value::Object(fields) => Ok(fields),
        _ => Err(invalid(place, "expected object")),
    }
}

/// Reads the known fields, and leaves the others as they are.
fn read(
    of: &mut Fields,
    place: &str,
    (required, optional): (&[Field], &[Field]),
) -> Result<(), Failure> {
    let known = required.iter().map(|field| (field, true));
    let known = known.chain(optional.iter().map(|field| (field, false)));
    for ((name, is), is_required) in known {
        let wrong = || invalid(&format!("{place}.{name}"), is.name());
        match of.get_mut(*name) {
            Some(value) => *value = is.read(value.take()).ok_or_else(wrong)?,
            None if is_required => return Err(wrong()),
            None => {}
        }
    }
    Ok(())
}

/// Keeps the known fields only.
fn only(of: Fields, (required, optional): (&[Field], &[Field])) -> Fields {
    let known = |name: &str| required.iter().chain(optional).any(|(own, _)| *own == name);
    of.into_iter().filter(|(name, _)| known(name)).collect()
}

pub fn resource(value: Value) -> Result<Fields, Failure> {
    let mut of = fields(value, "resource metadata")?;
    read(&mut of, "resource metadata", RESOURCE)?;
    Ok(of)
}

pub fn issuer(value: Value) -> Result<Fields, Failure> {
    let mut of = fields(value, "server metadata")?;
    read(&mut of, "server metadata", ISSUER)?;
    Ok(of)
}

pub fn openid(value: Value) -> Result<Fields, Failure> {
    let mut of = fields(value, "server metadata")?;
    read(&mut of, "server metadata", OPENID)?;
    Ok(only(of, OPENID))
}

pub fn client(value: Value) -> Result<Fields, Failure> {
    let mut of = fields(value, "client")?;
    read(&mut of, "client", CLIENT)?;
    for name in ["logo_uri", "tos_uri"] {
        if of.get(name).is_some_and(|value| value == "") {
            of.shift_remove(name);
        }
    }
    Ok(only(of, CLIENT))
}

/// A number as JavaScript makes one of a value.
fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Null => Some(0.0),
        Value::Bool(flag) => Some(f64::from(u8::from(*flag))),
        Value::Number(number) => number.as_f64(),
        Value::String(text) => js::finite_number(text),
        Value::Array(list) => match list.as_slice() {
            [] => Some(0.0),
            [Value::Bool(_)] => None,
            [one] => number(one),
            _ => None,
        },
        Value::Object(_) => None,
    }
}

pub fn tokens(value: Value) -> Result<Fields, Failure> {
    let of = fields(value, "tokens")?;
    let mut tokens = Fields::new();
    for (name, is_required) in [
        ("access_token", true),
        ("id_token", false),
        ("token_type", true),
        ("expires_in", false),
        ("scope", false),
        ("refresh_token", false),
    ] {
        let place = || format!("tokens.{name}");
        match of.get(name) {
            None if !is_required => {}
            Some(value) if name == "expires_in" => {
                let lasts = number(value).filter(|lasts| lasts.is_finite());
                let lasts = lasts.ok_or_else(|| invalid(&place(), "expected number"))?;
                tokens.insert(name.into(), written(lasts));
            }
            Some(value @ Value::String(_)) => {
                tokens.insert(name.into(), value.clone());
            }
            _ => return Err(invalid(&place(), "expected string")),
        }
    }
    Ok(tokens)
}

/// A number as JavaScript writes it, without a fraction where it has none.
fn written(number: f64) -> Value {
    match js::safe_integer(number) {
        Some(whole) => whole.into(),
        None => number.into(),
    }
}
