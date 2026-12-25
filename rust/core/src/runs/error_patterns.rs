//! How model providers and gateways word what went wrong. The patterns of
//! `packages/core/src/runs/run-error.ts` and `packages/contracts/src/runs/runs.ts`, as they are there.

use crate::patterns::Pattern;

pub static MODEL_OUTPUT_FAILURE: Pattern = Pattern::new(
    r#"^(?:Provider (?:finish_reason|stopped with): |Unhandled stop reason: |Provider returned an empty response\b|[Tt]ool call validation failed\b|Parsing failed\. The model generated output that could not be parsed\b|Upstream request failed: \[api_error\] Upstream response was not valid JSON\b|The model refused to complete the request\b|(?:Codex error: )?This content was flagged for possible cybersecurity risk\b|Cyber safeguards flagged this message\b|This request triggered cyber-related safeguards\b|(?:SAFETY|BLOCKLIST|PROHIBITED_CONTENT|SPII|RECITATION|IMAGE_(?:SAFETY|PROHIBITED_CONTENT|RECITATION))$|This request (?:triggered restrictions on [^\n.]{1,80} and )?was blocked (?:under|as it seems to violate) Anthropic's |(?:[\w.]+Error: )?unexpected tokens remaining in message header:|(?:Input|Output)(?: text| image)? data may contain inappropriate content\b)"#,
    "",
);
pub static MALFORMED_TOOL_CALL_ARGUMENTS: Pattern = Pattern::new(
    r#"^(?:Model returned invalid JSON arguments for (?:function|tool)\b|Invalid JSON arguments for function call\b|invalid function arguments json string\b|Failed to parse (?:tool|function) call arguments\b|Failed to parse function arguments\b)"#,
    "i",
);
pub static PROVIDER_ERROR_PREFIX: Pattern = Pattern::new(
    r#"^(?:[^\n():]{1,60} (?:API )?error \(\d{3}\):\s*|\d{3}(?:\s*:\s*|\s+))"#,
    "i",
);
pub static MODEL_GARBLED_OUTPUT: Pattern = Pattern::new(
    r#"^(?:(?:Provider (?:finish_reason|stopped with)|Unhandled stop reason): (?:MALFORMED_(?:RESPONSE|FUNCTION_CALL)|(?:network_)?error)$|Provider returned an empty response\b|[Tt]ool call validation failed\b|Parsing failed\. The model generated output that could not be parsed\b|Upstream request failed: \[api_error\] Upstream response was not valid JSON\b|(?:[\w.]+Error: )?unexpected tokens remaining in message header:)"#,
    "",
);
pub static MODEL_REQUEST_BLOCKED: Pattern =
    Pattern::new(r#"^(?:Codex error: )?Request blocked\.?$"#, "i");
pub static MODEL_OUTPUT_LIMIT_REACHED: Pattern =
    Pattern::new(r#"\bcut ?off by max_(?:completion_|output_)?tokens\b"#, "i");
pub static MALFORMED_KEY_HEADER: Pattern = Pattern::new(
    r#"^(?:TypeError: )?(?:Headers\.append: "[\s\S]*" is an invalid header value\.|Cannot convert argument to a ByteString because the character at index \d+ has a value of \d+ which is greater than 255\.)$"#,
    "",
);
pub static MODEL_UNAVAILABLE: Pattern = Pattern::new(
    r#"^(?:unsupported|unknown|unrecognized)[ _-]model\b(?![ :]+(?:parameters?|fields?|options?|settings?)\b)|\bmodel\b(?:(?!\.\s)[\s\S]){0,80}?\b(?:not found|does not exist|unavailable|not available|not supported|isn['\u2019]t supported|(?:is|has been) deprecated|does(?: not|n['\u2019]t) support|requires the use of|requires [\w -]{1,30}\bregions?|is hosted outside\b|is not a chat model|only supports (?:the )?(?:\/|[\w ./-]{1,40}\b(?:endpoint|API)\b))|\bnot supported (?:with|by|for) (?:this|the) model\b|^feature 'tool calls' is not (?:currently )?supported\b|^Invalid inference request\. Check the model's supported parameters\b|\bDEGRADED function cannot be invoked\b"#,
    "i",
);
pub static PROVIDER_CONTEXT_OVERFLOW: Pattern = Pattern::new(
    r#"context[_ -](?:length|size|window)|maximum context|exceeds the model context|prompt is too long|too many (?:tokens|images)|request too large"#,
    "i",
);
pub static EXPLICIT_SIZE_REFUSAL: Pattern = Pattern::new(
    r#"^(?:context_(?:length|size|window)_(?:exceeded|overflow)|exceed_context_size_error|(?:input|prompt)_too_long|request_too_large|too_many_images)$"#,
    "i",
);
pub static STATUSLESS_CONTEXT_REFUSAL: Pattern =
    Pattern::new(r#"^(?:the )?prompt is too long\b"#, "i");
pub static PROVIDER_RATE_LIMIT: Pattern = Pattern::new(
    r#"rate[_ -]limit|too many requests|tokens? per (?:minute|second)|resource[_ ]?exhausted|request limit reached"#,
    "i",
);
pub static PROVIDER_QUOTA_SIGNAL: Pattern = Pattern::new(
    r#"\b(?:quota|credits?|billing)\b|insufficient[_ ](?:quota|balance)"#,
    "i",
);
pub static UNREACHABLE_MODEL_SERVER: Pattern = Pattern::new(
    r#"ECONNREFUSED|connection refused|ENOTFOUND|getaddrinfo|EHOSTUNREACH|ENETUNREACH|EAI_AGAIN"#,
    "i",
);
pub static CONNECT_TIMEOUT: Pattern = Pattern::new(r#"\bUND_ERR_CONNECT_TIMEOUT\b"#, "");
pub static ENDPOINT_PAUSED: Pattern = Pattern::new(r#"\bendpoint is paused\b"#, "i");
pub static OUTPUT_LIMIT_PARAM: Pattern =
    Pattern::new(r#"^max_(?:completion_|output_)?tokens$"#, "");
pub static OPENROUTER: Pattern = Pattern::new(r#"\bopenrouter\b|openrouter_"#, "i");
pub static OPENAI: Pattern = Pattern::new(r#"\bopenai\b|openai_"#, "i");
pub static ANTHROPIC: Pattern = Pattern::new(r#"\banthropic\b|anthropic_"#, "i");
pub static FINANCIAL_QUOTA: Pattern = Pattern::new(
    r#"insufficient[_ ](?:quota|balance)|(?<![a-z])current[_ ]quota|credits?|funds|spend|budget|billing|openrouter_key_limit"#,
    "i",
);
pub static PER_MINUTE: Pattern = Pattern::new(r#"\b(?:rpm|tpm)\b"#, "i");
pub static SPENT: Pattern = Pattern::new(
    r#"\b(?:daily|weekly|monthly|usage)[\s\S]{0,30}limit|(?<![a-z])current[_ ]quota|\b(?:quota|insufficient[_ ](?:quota|credits?|funds|balance)|credit[_ ]balance|(?:no|out of|more|any) credits?)\b|(?:key|credit|spend|spending|budget|billing)[\s\S]{0,40}(?:limit|exceed|exhaust|insufficient)|(?:limit|insufficient)[\s\S]{0,30}(?:credit|spend|budget)|\blimit exceeded\b[\s\S]{0,120}\bupgrade to a paid account\b"#,
    "i",
);
pub static PERIOD: Pattern = Pattern::new(
    r#"\b(daily|weekly|monthly)\b(?:\s+\w+){0,2}\s+(?:limit|quota|cap|budget)|\b(?:limit|quota)\b[^.]{0,20}?\b(daily|weekly|monthly)\b|\bper[ -](day)\b"#,
    "i",
);
pub static NAMED_PERIOD: Pattern = Pattern::new(r#"^(daily|weekly|monthly)$"#, "i");
pub static KEY_LIMIT: Pattern = Pattern::new(r#"key[_ ]limit|\bkey\b[^.]{0,30}\blimit\b"#, "i");
pub static CREDIT_LIMIT: Pattern = Pattern::new(r#"credit|insufficient_quota|free[_ -]tier"#, "i");
pub static RESET: Pattern = Pattern::new(
    r#"\bresets?(?:\s+(?:at|on))?\s*(?:[:=]\s*)?(\d{4}-\d{2}-\d{2}(?:T[\d:.]+Z)?)"#,
    "i",
);
pub static RESET_DATE: Pattern = Pattern::new(r#"^\d{4}-\d{2}-\d{2}(?:T[\d:.]+Z)?$"#, "");
pub static ACCESS_TOKEN: Pattern =
    Pattern::new(r#"\bpersonal access tokens are not supported\b"#, "i");
pub static KEY_REFUSED: Pattern = Pattern::new(
    r#"(?:invalid|incorrect)[_ -](?:api[_ -])?key|api[_ -]?key[_ -](?:invalid|expired)|authentication_error|\bauthentication token (?:has|is) expired\b|\binvalidated oauth token\b|\bapi key is not scoped to a workspace\b"#,
    "i",
);
pub static AUTH: Pattern = Pattern::new(r#"auth|unauthorized|invalid|key"#, "i");
pub static NOT_INCLUDED: Pattern =
    Pattern::new(r#"^Model \S+ (?:is not|isn['’]t) included in "#, "i");
pub static TRAINS: Pattern = Pattern::new(
    r#"\b(?:trains?|training) on (?:request|prompt|user|your) data\b"#,
    "i",
);
pub static MODEL_NOT_FOUND: Pattern = Pattern::new(r#"model[_ -]not[_ -](?:found|supported)"#, "i");
pub static OVERLOADED: Pattern = Pattern::new(
    r#"overload|over capacity|temporarily unavailable|service unavailable"#,
    "i",
);
pub static CONNECTION_ERROR: Pattern = Pattern::new(r#"^connection error\.?$"#, "i");
pub static TIMED_OUT: Pattern = Pattern::new(
    r#"timed?[_ -]?out|timeout|ETIMEDOUT|stream ended|\bterminated\b|socket hang up|ECONNRESET|connection reset|fetch failed|network error"#,
    "i",
);
pub static EFFORT: Pattern = Pattern::new(r#"^Invalid effort level\b"#, "i");
pub static PREFIX: Pattern = Pattern::new(
    r#"^(?:[^\n():]{1,60} API error \((\d{3})\):\s*|(?:HTTP\s+)?(\d{3})(?:\s*:\s*|\s+|$))"#,
    "i",
);
pub static ACCESS_DENIED: Pattern = Pattern::new(r#"^AccessDeniedException\b"#, "");
pub static RESET_EPOCH: Pattern = Pattern::new(
    r#"\b(?:x-ratelimit-reset|resets?_at)\\?"?\s*[:=]\s*\\?"?(\d{10,13})(?!\d)"#,
    "i",
);
pub static RESET_DELAY: Pattern = Pattern::new(
    r#"\b(?:retry-after|resets_in_seconds|reset_after_seconds)\\?"?\s*[:=]\s*\\?"?(\d+)(?![\d.])"#,
    "i",
);
pub static DRAINING: Pattern = Pattern::new(
    r#"instance is draining[;,.:]? retry against the next instance"#,
    "i",
);
