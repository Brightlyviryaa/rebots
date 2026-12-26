//! The API's contract: every procedure's input and output, checked as the TypeScript side does.
//!
//! `packages/contracts` stays the source, because the web and mobile apps are built on it. Its
//! schemas reach this crate as `generated/contract.json`.

mod check;
pub mod issue;
pub mod rpc;
mod rules;
mod schema;
pub mod value;

use issue::Issue;
use schema::{NodeId, Output};
use value::Value;

pub struct Contract(schema::Contract);

/// One procedure of the API.
#[derive(Clone, Copy)]
pub struct Procedure<'a> {
    contract: &'a schema::Contract,
    sides: schema::Procedure,
}

type Checked = Result<Value, Vec<Issue>>;

impl Contract {
    /// Reads the exported contract. It fails when a rule there has no Rust version.
    pub fn load() -> Result<Self, String> {
        schema::Contract::load(include_str!("../generated/contract.json")).map(Self)
    }

    /// A procedure by its path, such as `threads/list`.
    pub fn procedure(&self, path: &str) -> Option<Procedure<'_>> {
        let sides = *self.0.procedures.get(path)?;
        Some(Procedure {
            contract: &self.0,
            sides,
        })
    }

    /// Checks a value no procedure carries, by the name `rust-contract-shapes.ts` gives its schema.
    pub fn shape(&self, name: &str, value: &Value) -> Checked {
        // A name nothing has accepts nothing.
        let id = self.0.shapes.get(name).copied().unwrap_or(NodeId::MAX);
        self.0.check(id, value, Vec::new()).into_result()
    }

    pub fn procedures(&self) -> impl Iterator<Item = &str> {
        self.0.procedures.keys().map(String::as_str)
    }
}

impl Procedure<'_> {
    fn check(&self, id: NodeId, value: &Value) -> Checked {
        self.contract.check(id, value, Vec::new()).into_result()
    }

    pub fn input(&self, value: Value) -> Checked {
        match self.sides.input {
            Some(id) => self.check(id, &value),
            None => Ok(value),
        }
    }

    /// What a handler answers, without anything the contract does not name.
    pub fn output(&self, value: Value) -> Checked {
        match self.sides.output {
            Output::Value(id) => self.check(id, &value),
            _ => Ok(value),
        }
    }

    /// Checks a value against one field of what the procedure takes. Nothing when it does not match.
    pub fn field(&self, name: &str, value: &Value) -> Option<Value> {
        let id = self.contract.property_of(self.sides.input?, name)?;
        self.check(id, value).ok()
    }

    /// Checks a value against one part of the answer, which lists and optional values on the way
    /// do not count for. Nothing when it does not match.
    pub fn part(&self, path: &[&str], value: &Value) -> Option<Value> {
        let Output::Value(answer) = self.sides.output else {
            return None;
        };
        let step = |id, key: &&str| self.contract.property_of(id, key);
        let id = path.iter().try_fold(answer, step)?;
        self.check(id, value).ok()
    }

    /// One event of a stream.
    pub fn event(&self, value: Value) -> Checked {
        match self.sides.output {
            Output::Events(id) => self.check(id, &value),
            _ => Ok(value),
        }
    }

    pub fn is_stream(&self) -> bool {
        matches!(self.sides.output, Output::Events(_))
    }
}
