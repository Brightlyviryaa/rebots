//! Checks a value against a schema the way Zod does, giving the value it reads from it.
//!
//! What Zod answers is part of the API: clients show its messages, and which rule speaks first
//! depends on the order here.

use std::collections::{HashMap, HashSet};

use rakazo_core::js;
use regress::Regex;
use url::Url;

use crate::issue::{After, Issue, Kind, Segment, shown};
use crate::rules::{Found, Scope};
use crate::schema::{Check, Contract, Node, NodeId, Presence, Rest, Schema, Test};
use crate::value::{Object, Value};

/// A value on its way through its schemas.
pub(crate) struct Checked {
    pub value: Value,
    pub issues: Vec<Issue>,
    /// Set when a step failed that the rest depended on.
    stopped: bool,
}

impl Checked {
    pub fn into_result(self) -> Result<Value, Vec<Issue>> {
        if self.issues.is_empty() {
            Ok(self.value)
        } else {
            Err(self.issues)
        }
    }

    fn new(value: Value, issues: Vec<Issue>) -> Self {
        Self {
            value,
            issues,
            stopped: false,
        }
    }

    fn with(mut self, issue: Issue) -> Self {
        self.issues.push(issue);
        self
    }

    fn is_aborted(&self) -> bool {
        self.stopped
            || self
                .issues
                .iter()
                .any(|issue| issue.after != After::Continue)
    }

    fn is_stopped(&self) -> bool {
        self.stopped || self.issues.iter().any(|issue| issue.after == After::Stop)
    }

    fn adopt(&mut self, segment: &str, issues: Vec<Issue>) {
        let issues = issues.into_iter().map(|issue| issue.within(segment));
        self.issues.extend(issues);
    }

    fn adopt_item(&mut self, index: usize, issues: Vec<Issue>) {
        let issues = issues.into_iter().map(|issue| issue.within(index));
        self.issues.extend(issues);
    }
}

fn expected(what: &str, input: &Value) -> String {
    format!(
        "Invalid input: expected {what}, received {}",
        input.type_name()
    )
}

pub(crate) fn matches(pattern: &Regex, text: &str) -> bool {
    if text.is_ascii() {
        pattern.find_ascii(text).is_some()
    } else {
        pattern.find(text).is_some()
    }
}

impl Node {
    /// The schema's own words, or the usual ones.
    fn says(&self, usual: impl FnOnce() -> String) -> String {
        self.message.clone().unwrap_or_else(usual)
    }

    fn mistyped(&self, what: &str, input: &Value, issues: Vec<Issue>) -> Checked {
        // Only a length check still looks at a value of another type.
        let measured =
            |check: &Check| matches!(check.test, Test::MinLength(_) | Test::MaxLength(_));
        let kept = if self.checks.iter().any(measured) {
            input.clone()
        } else {
            Value::Undefined
        };
        let message = self.says(|| expected(what, input));
        Checked::new(kept, issues).with(Issue::new(message, After::Mistyped))
    }

    /// The longest array the first checks allow, so a longer one is refused before its items are read.
    fn refuses_length(&self, length: usize) -> Option<Issue> {
        for check in &self.checks {
            match check.test {
                Test::MinLength(_) => {}
                #[allow(clippy::cast_precision_loss)]
                Test::MaxLength(limit) if length as f64 > limit => {
                    let message = check.says(self, || too_big("array", limit));
                    return Some(Issue::new(message, After::Stop));
                }
                Test::MaxLength(_) => {}
                _ => break,
            }
        }
        None
    }
}

fn sized(what: &str, order: &str, limit: f64) -> String {
    let limit = js::number_text(limit);
    match what {
        "string" => format!("expected string to have {order}{limit} characters"),
        "array" => format!("expected array to have {order}{limit} items"),
        other => format!("expected {other} to be {order}{limit}"),
    }
}

fn too_big(what: &str, limit: f64) -> String {
    format!("Too big: {}", sized(what, "<=", limit))
}

fn too_small(what: &str, limit: f64) -> String {
    format!("Too small: {}", sized(what, ">=", limit))
}

/// `value.length` as a limit sees it, with the kind of thing it was measured on.
#[allow(clippy::cast_precision_loss)]
fn length_of(value: &Value) -> Option<(f64, &'static str)> {
    match value {
        Value::String(text) => Some((text.chars().count() as f64, "string")),
        Value::Array(items) => Some((items.len() as f64, "array")),
        Value::Object(object) => {
            let length = match object.get("length")? {
                Value::Undefined => return None,
                Value::Number(number) => *number,
                Value::Null => 0.0,
                Value::Bool(value) => f64::from(u8::from(*value)),
                Value::String(text) => js::parse_number(text).unwrap_or(f64::NAN),
                _ => f64::NAN,
            };
            Some((length, "unknown"))
        }
        _ => None,
    }
}

impl Check {
    fn says(&self, owner: &Node, usual: impl FnOnce() -> String) -> String {
        self.message.clone().unwrap_or_else(|| owner.says(usual))
    }

    fn measures(&self) -> bool {
        matches!(self.test, Test::MinLength(_) | Test::MaxLength(_))
    }

    fn run(&self, contract: &Contract, owner: &Node, checked: &mut Checked) {
        let after = if self.abort {
            After::Stop
        } else {
            After::Continue
        };
        let refusal = match &self.test {
            Test::MinLength(limit) => length_of(&checked.value)
                .filter(|(length, _)| !matches!(length.partial_cmp(limit), Some(o) if o.is_ge()))
                .map(|(_, what)| too_small(what, *limit)),
            Test::MaxLength(limit) => length_of(&checked.value)
                .filter(|(length, _)| !matches!(length.partial_cmp(limit), Some(o) if o.is_le()))
                .map(|(_, what)| too_big(what, *limit)),
            Test::AtLeast { limit, inclusive } => {
                let number = checked.value.as_number().unwrap_or(f64::NAN);
                let holds = number > *limit || (*inclusive && number == *limit);
                let order = if *inclusive { ">=" } else { ">" };
                (!holds).then(|| format!("Too small: {}", sized("number", order, *limit)))
            }
            Test::AtMost { limit, inclusive } => {
                let number = checked.value.as_number().unwrap_or(f64::NAN);
                let holds = number < *limit || (*inclusive && number == *limit);
                let order = if *inclusive { "<=" } else { "<" };
                (!holds).then(|| format!("Too big: {}", sized("number", order, *limit)))
            }
            Test::SafeInteger => {
                let number = checked.value.as_number().unwrap_or(f64::NAN);
                if number.fract() != 0.0 {
                    let message = self.says(owner, || expected("int", &checked.value));
                    checked.issues.push(Issue::new(message, After::Stop));
                    return;
                }
                const LARGEST: f64 = 9_007_199_254_740_991.0;
                (js::safe_integer(number).is_none()).then(|| {
                    if number > 0.0 {
                        too_big("int", LARGEST)
                    } else {
                        too_small("int", -LARGEST)
                    }
                })
            }
            Test::StartsWith(prefix) => {
                let holds = checked
                    .value
                    .as_str()
                    .is_some_and(|text| text.starts_with(prefix));
                (!holds).then(|| format!("Invalid string: must start with \"{prefix}\""))
            }
            Test::Pattern { shown, pattern } => {
                let holds = checked
                    .value
                    .as_str()
                    .is_some_and(|text| matches(pattern, text));
                (!holds).then(|| shown.clone())
            }
            Test::Url { protocol } => {
                let text = js::trim(checked.value.as_str().unwrap_or_default());
                let url = Url::parse(text);
                let holds = url.as_ref().is_ok_and(|url| {
                    protocol
                        .as_ref()
                        .is_none_or(|wanted| matches(wanted, url.scheme()))
                });
                if url.is_ok() {
                    checked.value = text.replace(['\t', '\n', '\r'], "").into();
                }
                (!holds).then(|| "Invalid URL".into())
            }
            Test::Overwrite(rule) => {
                if let Value::String(text) = &checked.value {
                    checked.value = rule(text).into();
                }
                None
            }
            Test::Refine(rule, given, path) => {
                let scope = Scope { contract, given };
                if !rule(&checked.value, &scope) {
                    let message = self.says(owner, || "Invalid input".into());
                    let path = path.iter().map(|key| key.as_str().into()).collect();
                    checked.issues.push(Issue::new(message, after).at(path));
                }
                return;
            }
            Test::SuperRefine(rule, given) => {
                let mut found = Found::default();
                rule(&checked.value, &Scope { contract, given }, &mut found);
                for (message, path) in found.0 {
                    let message =
                        message.unwrap_or_else(|| self.says(owner, || "Invalid input".into()));
                    checked.issues.push(Issue::new(message, after).at(path));
                }
                return;
            }
        };
        if let Some(usual) = refusal {
            let message = self.says(owner, || usual);
            checked.issues.push(Issue::new(message, after));
        }
    }
}

impl Contract {
    pub fn check(&self, id: NodeId, input: &Value, issues: Vec<Issue>) -> Checked {
        let node = self.node(id);
        let mut checked = self.read(node, input, issues);
        if node.checks.is_empty() {
            return checked;
        }
        let mut aborted = checked.is_aborted();
        for check in &node.checks {
            if check.measures() {
                if checked.is_stopped() {
                    continue;
                }
            } else if aborted {
                continue;
            }
            let before = checked.issues.len();
            check.run(self, node, &mut checked);
            let mut raised = checked.issues.iter().skip(before);
            aborted = aborted || raised.any(|issue| issue.after != After::Continue);
        }
        checked
    }

    fn read(&self, node: &Node, input: &Value, issues: Vec<Issue>) -> Checked {
        let is = |right: bool, what: &str, issues| {
            if right {
                Checked::new(input.clone(), issues)
            } else {
                node.mistyped(what, input, issues)
            }
        };
        match &node.schema {
            Schema::String => is(matches!(input, Value::String(_)), "string", issues),
            Schema::Number => {
                let finite = input.as_number().is_some_and(f64::is_finite);
                is(finite, "number", issues)
            }
            Schema::Boolean => is(matches!(input, Value::Bool(_)), "boolean", issues),
            Schema::Null => is(matches!(input, Value::Null), "null", issues),
            Schema::Never => node.mistyped("never", input, issues),
            Schema::Void => is(input.is_undefined(), "void", issues),
            Schema::Anything => Checked::new(input.clone(), issues),
            Schema::Template(pattern) => match input.as_str() {
                None => node.mistyped("string", input, issues),
                Some(text) if matches(pattern, text) => Checked::new(input.clone(), issues),
                Some(_) => Checked::new(input.clone(), issues).with(Issue::new(
                    node.says(|| "Invalid input".into()),
                    After::Mistyped,
                )),
            },
            Schema::OneOf(values) => {
                if values.contains(input) {
                    return Checked::new(input.clone(), issues);
                }
                let message = node.says(|| match values.as_slice() {
                    [only] => format!("Invalid input: expected {}", shown(only)),
                    _ => {
                        let values: Vec<_> = values.iter().map(shown).collect();
                        format!("Invalid option: expected one of {}", values.join("|"))
                    }
                });
                Checked::new(Value::Undefined, issues).with(Issue::new(message, After::Mistyped))
            }
            Schema::Object { shape, known, rest } => {
                let empty = Object::new();
                let input = match input {
                    Value::Object(object) => object,
                    // None of its properties are ones a schema asks for.
                    Value::Other(other) if other.name != "bigint" => &empty,
                    _ => return node.mistyped("object", input, issues),
                };
                let mut checked = Checked::new(Value::Undefined, issues);
                let mut object = Object::new();
                for (key, id) in shape {
                    self.property(key, *id, input, &mut object, &mut checked);
                }
                let mut unrecognized = Vec::new();
                for key in input.keys().filter(|key| !known.contains(*key)) {
                    match rest {
                        Rest::Drop => break,
                        Rest::Refuse => unrecognized.push(key.to_owned()),
                        Rest::Check(_) if key == "__proto__" => {}
                        Rest::Check(id) => {
                            self.property(key, *id, input, &mut object, &mut checked);
                        }
                    }
                }
                self.report_unrecognized(node, unrecognized, &mut checked);
                checked.value = object.into();
                checked
            }
            Schema::Array(element) => {
                let Value::Array(items) = input else {
                    return node.mistyped("array", input, issues);
                };
                let mut checked = Checked::new(Value::Undefined, issues);
                if let Some(refusal) = node.refuses_length(items.len()) {
                    return checked.with(refusal);
                }
                let mut array = Vec::with_capacity(items.len());
                for (index, item) in items.iter().enumerate() {
                    let result = self.check(*element, item, Vec::new());
                    checked.adopt_item(index, result.issues);
                    array.push(result.value);
                }
                checked.value = Value::Array(array);
                checked
            }
            Schema::Tuple { items, rest } => self.read_tuple(node, items, *rest, input, issues),
            Schema::Record { .. } => self.read_record(node, input, issues),
            Schema::Union(options) => self.read_union(node, options, input, issues),
            Schema::Tagged { tag, options } => {
                let object = match input {
                    Value::Object(_) => true,
                    Value::Other(other) => other.name != "bigint",
                    _ => false,
                };
                if !object {
                    return node.mistyped("object", input, issues);
                }
                let value = input.at(tag);
                let option = options.iter().find(|(known, _)| known == value);
                if let Some((_, Some(id))) = option {
                    return self.check(*id, input, issues);
                }
                let message = node.says(|| {
                    let known = options.iter().filter(|(_, option)| option.is_some());
                    let known: Vec<_> = known
                        .map(|(value, _)| match value {
                            Value::String(text) => format!("'{text}'"),
                            other => format!("'{}'", shown(other)),
                        })
                        .collect();
                    format!(
                        "Invalid discriminator value. Expected {}",
                        known.join(" | ")
                    )
                });
                let issue = Issue::new(message, After::Mistyped).at(vec![tag.as_str().into()]);
                Checked::new(Value::Undefined, issues).with(issue)
            }
            Schema::Intersection(left, right) => {
                let left = self.check(*left, input, Vec::new());
                let right = self.check(*right, input, Vec::new());
                combine(left, right, issues)
            }
            Schema::Optional(inner) => {
                if !input.is_undefined() {
                    return self.check(*inner, input, issues);
                }
                let mut checked = Checked::new(Value::Undefined, issues);
                if self.node(*inner).optin == Some(Presence::Defaulted) {
                    let result = self.check(*inner, input, Vec::new());
                    if result.issues.is_empty() {
                        checked.value = result.value;
                    }
                }
                checked
            }
            Schema::Nullable(inner) => match input {
                Value::Null => Checked::new(Value::Null, issues),
                _ => self.check(*inner, input, issues),
            },
            Schema::NonOptional(inner) => {
                let checked = self.check(*inner, input, issues);
                if checked.issues.is_empty() && checked.value.is_undefined() {
                    let message = node.says(|| expected("nonoptional", &Value::Undefined));
                    return checked.with(Issue::new(message, After::Mistyped));
                }
                checked
            }
            Schema::Default(inner, default) => {
                if input.is_undefined() {
                    return Checked::new(default.clone(), issues);
                }
                let mut checked = self.check(*inner, input, issues);
                if checked.value.is_undefined() {
                    checked.value = default.clone();
                }
                checked
            }
            Schema::Catch(inner, instead) => {
                let checked = self.check(*inner, input, Vec::new());
                let is_right = checked.issues.is_empty();
                let value = if is_right {
                    checked.value
                } else {
                    instead.clone()
                };
                Checked::new(value, issues)
            }
            Schema::Pipe(first, next) => {
                let mut checked = self.check(*first, input, issues);
                let passes = |issue: &Issue| matches!(issue.kind, Kind::Unrecognized { .. });
                if checked.issues.iter().all(passes) {
                    return self.check(*next, &checked.value, checked.issues);
                }
                checked.stopped = true;
                checked
            }
            Schema::Transform(rule, given) => {
                let mut found = Found::default();
                let scope = Scope {
                    contract: self,
                    given,
                };
                let mut checked = Checked::new(rule(input, &scope, &mut found), issues);
                for (message, path) in found.0 {
                    let message = message.unwrap_or_else(|| node.says(|| "Invalid input".into()));
                    checked
                        .issues
                        .push(Issue::new(message, After::Mistyped).at(path));
                }
                checked
            }
            Schema::Lazy(inner) => self.check(*inner, input, issues),
        }
    }

    fn property(
        &self,
        key: &str,
        id: NodeId,
        input: &Object,
        object: &mut Object,
        checked: &mut Checked,
    ) {
        if key == "__proto__" {
            return;
        }
        let Node { optin, optout, .. } = self.node(id);
        let present = input.contains(key);
        let result = self.check(id, input.get(key).unwrap_or(&Value::Undefined), Vec::new());
        if !present && *optout && optin.is_some() {
            // A missing optional property that is not replaced stays missing, whatever was said.
            if *optin == Some(Presence::Optional) || !result.issues.is_empty() {
                return;
            }
        }
        let silent = result.issues.is_empty();
        checked.adopt(key, result.issues);
        if !present && optin.is_none() {
            if silent {
                let message = expected("nonoptional", &Value::Undefined);
                let issue = Issue::new(message, After::Mistyped).at(vec![key.into()]);
                checked.issues.push(issue);
            }
            return;
        }
        if !result.value.is_undefined()
            || present
            || (*optin == Some(Presence::Defaulted) && !*optout)
        {
            object.insert(key, result.value);
        }
    }

    fn report_unrecognized(&self, node: &Node, keys: Vec<String>, checked: &mut Checked) {
        if !keys.is_empty() {
            let issue = Issue::unrecognized(keys, node.message.as_deref());
            checked.issues.push(issue);
        }
    }

    fn read_tuple(
        &self,
        node: &Node,
        items: &[NodeId],
        rest: Option<NodeId>,
        input: &Value,
        issues: Vec<Issue>,
    ) -> Checked {
        let Value::Array(input) = input else {
            return node.mistyped("tuple", input, issues);
        };
        // Where the items start that may be left out.
        let start = |omittable: &dyn Fn(&Node) -> bool| {
            let last = items.iter().rposition(|id| !omittable(self.node(*id)));
            last.map_or(0, |last| last + 1)
        };
        let needed = start(&|item| item.optin.is_some());
        let given = start(&|item| item.optout);
        let mut checked = Checked::new(Value::Array(Vec::new()), issues);
        #[allow(clippy::cast_precision_loss)]
        if rest.is_none() {
            if input.len() < needed {
                let message = node.says(|| too_small("array", needed as f64));
                return checked.with(Issue::new(message, After::Mistyped));
            }
            if input.len() > items.len() {
                let message = node.says(|| too_big("array", items.len() as f64));
                checked.issues.push(Issue::new(message, After::Mistyped));
            }
        }
        let mut array = Vec::with_capacity(input.len());
        let mut fixed = Vec::new();
        for (index, id) in items.iter().enumerate() {
            let item = input.get(index);
            let result = self.check(*id, item.unwrap_or(&Value::Undefined), Vec::new());
            if item.is_none() && index >= given {
                let absent = self.node(*id).optin == Some(Presence::Optional);
                if absent || !result.issues.is_empty() {
                    break;
                }
            }
            fixed.extend(result.issues.into_iter().map(|issue| issue.within(index)));
            array.push(result.value);
        }
        if let Some(rest) = rest {
            for (index, item) in input.iter().enumerate().skip(items.len()) {
                let result = self.check(rest, item, Vec::new());
                checked.adopt_item(index, result.issues);
                array.push(result.value);
            }
        }
        // The rest is reported before the fixed items.
        checked.issues.extend(fixed);
        while array.len() > input.len()
            && array.last().is_some_and(Value::is_undefined)
            && items
                .get(array.len() - 1)
                .is_some_and(|id| self.node(*id).optout)
        {
            array.pop();
        }
        checked.value = Value::Array(array);
        checked
    }

    fn read_record(&self, node: &Node, input: &Value, issues: Vec<Issue>) -> Checked {
        let Schema::Record {
            key: key_schema,
            element,
            loose,
            required,
            listed,
        } = &node.schema
        else {
            return Checked::new(Value::Undefined, issues);
        };
        let Value::Object(input) = input else {
            return node.mistyped("record", input, issues);
        };
        let mut checked = Checked::new(Value::Undefined, issues);
        let mut object = Object::new();
        let mut unrecognized = Vec::new();
        let property = |value: &Value| match value {
            Value::String(text) => Some(text.clone()),
            Value::Number(number) => Some(js::number_text(*number)),
            _ => None,
        };
        let entry = |key: &str, name: &Value, checked: &mut Checked, object: &mut Object| {
            let Some(name) = property(name).filter(|name| name != "__proto__") else {
                return;
            };
            let value = input.get(key).unwrap_or(&Value::Undefined);
            let result = self.check(*element, value, Vec::new());
            checked.adopt(key, result.issues);
            object.insert(name, result.value);
        };
        let refused = |key: &str| {
            let message = node.says(|| "Invalid key in record".into());
            let mut issue = Issue::new(message, After::Mistyped).at(vec![key.into()]);
            issue.kind = Kind::InvalidKey;
            issue
        };
        if let Some(required) = required {
            let known: Vec<_> = required.iter().filter_map(property).collect();
            for (name, value) in known.iter().zip(required) {
                if name == "__proto__" {
                    continue;
                }
                let result = self.check(*key_schema, value, Vec::new());
                if result.issues.is_empty() {
                    entry(name, &result.value, &mut checked, &mut object);
                } else {
                    checked.issues.push(refused(name));
                }
            }
            for (key, value) in input
                .iter()
                .filter(|(key, _)| !known.iter().any(|k| k == key))
            {
                if !loose {
                    unrecognized.push(key.to_owned());
                } else if key != "__proto__" {
                    object.insert(key, value.clone());
                }
            }
        } else {
            for (key, value) in input.iter().filter(|(key, _)| *key != "__proto__") {
                let mut result = self.check(*key_schema, &key.into(), Vec::new());
                if !result.issues.is_empty()
                    && let Some(number) = plain_number(key)
                {
                    let retried = self.check(*key_schema, &number.into(), Vec::new());
                    if retried.issues.is_empty() {
                        result = retried;
                    }
                }
                if result.issues.is_empty() {
                    entry(key, &result.value, &mut checked, &mut object);
                } else if *loose {
                    object.insert(key, value.clone());
                } else if *listed {
                    unrecognized.push(key.to_owned());
                } else {
                    checked.issues.push(refused(key));
                }
            }
        }
        self.report_unrecognized(node, unrecognized, &mut checked);
        checked.value = object.into();
        checked
    }

    fn read_union(
        &self,
        node: &Node,
        options: &[NodeId],
        input: &Value,
        issues: Vec<Issue>,
    ) -> Checked {
        if let [only] = options {
            return self.check(*only, input, issues);
        }
        let mut usable = Vec::new();
        for id in options {
            let result = self.check(*id, input, Vec::new());
            if result.issues.is_empty() {
                return result;
            }
            if !result.is_aborted() {
                usable.push(result);
            }
        }
        if usable.len() == 1
            && let Some(result) = usable.pop()
        {
            return result;
        }
        let message = node.says(|| "Invalid input".into());
        Checked::new(Value::Undefined, issues).with(Issue::new(message, After::Mistyped))
    }
}

/// The number a key such as `12` or `-0.5` writes.
fn plain_number(key: &str) -> Option<f64> {
    let digits = key.strip_prefix('-').unwrap_or(key);
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, "0"));
    let numeric = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    (numeric(whole) && numeric(fraction)).then(|| key.parse().ok())?
}

/// Joins both sides of an intersection. A key only one side does not know is fine.
fn combine(left: Checked, right: Checked, issues: Vec<Issue>) -> Checked {
    let mut checked = Checked::new(Value::Undefined, issues);
    let mut sides: [Vec<Issue>; 2] = Default::default();
    for (side, issues) in sides.iter_mut().zip([left.issues, right.issues]) {
        for issue in issues {
            let about_keys = match issue.kind {
                Kind::Plain => false,
                Kind::Unrecognized { .. } => issue.is_at_top(),
                Kind::InvalidKey => issue.only_key().is_some(),
            };
            let kept = if about_keys {
                &mut *side
            } else {
                &mut checked.issues
            };
            kept.push(issue);
        }
    }
    let [left_side, right_side] = &sides;
    let right_keys: HashSet<_> = right_side.iter().flat_map(refused_keys).collect();
    let mut seen = HashSet::new();
    let both = left_side.iter().flat_map(refused_keys);
    let both = both.filter(|key| right_keys.contains(key) && seen.insert(*key));
    let mut listed = None;
    let mut alone = HashMap::new();
    for issue in left_side.iter().chain(right_side) {
        match &issue.kind {
            Kind::Unrecognized { keys, .. } => {
                listed.get_or_insert_with(|| (issue, keys.iter().collect::<HashSet<_>>()));
            }
            _ => {
                for key in refused_keys(issue) {
                    alone.entry(key).or_insert(issue);
                }
            }
        }
    }
    let known = |key: &&String| listed.as_ref().is_some_and(|(_, keys)| keys.contains(key));
    let (together, others): (Vec<_>, Vec<_>) = both.partition(known);
    if let Some((issue, _)) = listed.as_ref().filter(|_| !together.is_empty()) {
        let keys = together.into_iter().cloned().collect();
        checked.issues.push(issue.about(keys));
    }
    let others = others.into_iter().filter_map(|key| alone.get(key));
    checked.issues.extend(others.map(|issue| (*issue).clone()));
    match merge(left.value, right.value) {
        Some(value) => checked.value = value,
        None if checked.is_aborted() => {}
        None => {
            let message = "Invalid input: the two sides read it differently";
            checked.issues.push(Issue::new(message, After::Stop));
        }
    }
    checked
}

/// The keys an issue refuses.
fn refused_keys(issue: &Issue) -> impl Iterator<Item = &String> {
    let (keys, key) = match &issue.kind {
        Kind::Unrecognized { keys, .. } => (keys.as_slice(), None),
        _ => (&[][..], issue.only_key()),
    };
    keys.iter().chain(key)
}

fn merge(left: Value, right: Value) -> Option<Value> {
    match (left, right) {
        (Value::Object(left), Value::Object(right)) => {
            let mut merged = left;
            for (key, value) in right {
                if key == "__proto__" {
                    continue;
                }
                match merged.get_mut(&key) {
                    Some(held) => *held = merge(std::mem::take(held), value)?,
                    None => merged.insert(key, value),
                }
            }
            Some(merged.into())
        }
        (Value::Array(left), Value::Array(right)) if left.len() == right.len() => {
            let pairs = left.into_iter().zip(right);
            let merged: Option<Vec<_>> = pairs.map(|(left, right)| merge(left, right)).collect();
            merged.map(Value::Array)
        }
        (left, right) => (left == right).then_some(left),
    }
}

/// A place in a value, for the rules that name one.
pub(crate) type Path = Vec<Segment>;
