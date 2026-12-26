//! What a tool server can do. Mirrors `listMcpTools` in `packages/adapters/src/mcp/remote-mcp.ts`
//! and the shapes of `@modelcontextprotocol/sdk`.

use rakazo_core::failure::Failure;
use rakazo_core::js;
use rakazo_core::logging::Logger;
use serde_json::{Map, Value};

use crate::message::{Fields, invalid, is_object};

/// What a tool says of itself for people and models.
#[derive(Clone, Debug)]
pub struct Tool {
    pub name: String,
    pub description: Option<String>,
    pub destroys: bool,
    /// Nothing where it does not say.
    pub only_reads: Option<bool>,
    pub input: Map<String, Value>,
}

/// How many tools of one server are used, and how many pages of them are asked for.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub tools: usize,
    pub pages: usize,
}

impl Limits {
    pub fn from_env(env: &dyn Fn(&str) -> Option<String>) -> Self {
        let read = |name: &str, usual: usize| {
            let given = env(name).and_then(|text| js::parse_number(&text));
            let given = given.and_then(js::safe_integer);
            let given = given.and_then(|given| usize::try_from(given).ok());
            given.filter(|given| *given > 0).unwrap_or(usual)
        };
        Self {
            tools: read("MCP_MAX_TOOLS", 250),
            pages: read("MCP_MAX_PAGES", 20),
        }
    }
}

/// The schema of what goes in or comes out, which has to be an object's.
fn check_schema(fields: &Fields) -> Result<(), Failure> {
    if fields.of.get("type").and_then(Value::as_str) != Some("object") {
        return Err(invalid(&fields.at("type"), "expected \"object\""));
    }
    if let Some(properties) = fields.within("properties")?
        && !properties.of.values().all(is_object)
    {
        return Err(invalid(&properties.place, "expected objects"));
    }
    fields.text_list("required")
}

fn check_icons(fields: &Fields) -> Result<(), Failure> {
    for (index, icon) in fields.list("icons")?.into_iter().flatten().enumerate() {
        let icon = Fields::new(icon, format!("{}[{index}]", fields.at("icons")))?;
        icon.text("src")?;
        icon.texts(&["mimeType"])?;
        icon.text_list("sizes")?;
        let is_theme = |theme: &Value| theme == "light" || theme == "dark";
        icon.check("theme", "expected \"light\" or \"dark\"", is_theme)?;
    }
    Ok(())
}

/// Who a server says it is.
pub fn check_server(fields: &Fields) -> Result<(), Failure> {
    fields.text("name")?;
    fields.text("version")?;
    fields.texts(&["title", "websiteUrl", "description"])?;
    check_icons(fields)
}

fn tool(value: &Value, place: String) -> Result<Tool, Failure> {
    let fields = Fields::new(value, place)?;
    let name = fields.text("name")?.to_owned();
    fields.texts(&["title", "description"])?;
    check_icons(&fields)?;
    let input = fields.within("inputSchema")?;
    let input = input.ok_or_else(|| invalid(&fields.at("inputSchema"), "expected object"))?;
    check_schema(&input)?;
    let hints = fields.within("annotations")?;
    if let Some(hints) = &hints {
        hints.texts(&["title"])?;
        let names = [
            "readOnlyHint",
            "destructiveHint",
            "idempotentHint",
            "openWorldHint",
        ];
        hints.flags(&names)?;
    }
    if let Some(execution) = fields.within("execution")? {
        let is_known = |it: &Value| it == "required" || it == "optional" || it == "forbidden";
        execution.check("taskSupport", "expected one of the known values", is_known)?;
    }
    fields.within("_meta")?;
    let hint = |name: &str| {
        let hints = hints.as_ref().and_then(|hints| hints.of.get(name));
        hints.and_then(Value::as_bool)
    };
    let description = fields.of.get("description").and_then(Value::as_str);
    Ok(Tool {
        description: description.map(str::to_owned),
        destroys: hint("destructiveHint") == Some(true),
        only_reads: hint("readOnlyHint"),
        input: input.of.clone(),
        name,
    })
}

/// Whether a tool is for models, and not only for the pages that servers show.
fn is_for_models(tool: &Value) -> bool {
    match tool.pointer("/_meta/ui/visibility") {
        Some(Value::Array(whom)) => whom.iter().any(|whom| whom == "model"),
        _ => true,
    }
}

/// Logs the tools that say something wrong about what comes out of them. They can still be used.
fn tell_unchecked(result: &Map<String, Value>, log: &Logger) {
    let tools = result.get("tools").and_then(Value::as_array);
    let is_unchecked = |tool: &&Value| {
        let output = tool.get("outputSchema");
        let output = output.map(|output| Fields::new(output, "outputSchema"));
        output.is_some_and(|output| output.and_then(|it| check_schema(&it)).is_err())
    };
    let name = |tool: &Value| shortened(tool.get("name").and_then(Value::as_str).unwrap_or(""));
    let unchecked = tools.into_iter().flatten().filter(is_unchecked);
    let mut unchecked: Vec<String> = unchecked.map(name).collect();
    if unchecked.is_empty() {
        return;
    }
    let count = unchecked.len();
    unchecked.truncate(8);
    log.warn(
        "mcp tool output schema is not an object schema; listing the tool without it",
        &[("tools", unchecked.into()), ("toolCount", count.into())],
    );
}

/// Reads one page of tools, and says where the next one starts.
pub fn page(
    result: &Map<String, Value>,
    log: &Logger,
) -> Result<(Vec<Tool>, Option<String>), Failure> {
    let result = Fields {
        of: result,
        place: "result".into(),
    };
    tell_unchecked(result.of, log);
    result.about()?;
    result.texts(&["nextCursor"])?;
    let listed = result.list("tools")?;
    let listed = listed.ok_or_else(|| invalid(&result.at("tools"), "expected array"))?;
    let mut tools = Vec::new();
    for (index, value) in listed.iter().enumerate() {
        let read = tool(value, format!("{}[{index}]", result.at("tools")))?;
        if is_for_models(value) {
            tools.push(read);
        }
    }
    let next = result.of.get("nextCursor").and_then(Value::as_str);
    let next = next.filter(|next| !next.is_empty()).map(str::to_owned);
    Ok((tools, next))
}

fn shortened(name: &str) -> String {
    match js::prefix(name, 120) {
        short if short.len() < name.len() => format!("{short}..."),
        name => name.to_owned(),
    }
}
