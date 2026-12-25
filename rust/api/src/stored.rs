//! JSON columns read through the contract, so a row an older release or a bug wrote in another shape
//! is handled where it is read. Mirrors `packages/db/src/database/json-column.ts`.

use std::collections::HashSet;
use std::sync::Mutex;

use rakazo_contract::value::Value;
use rakazo_core::locks::hold;

use crate::rpc::Services;

const WARNED_MAX: usize = 1000;

/// A column whose shape a procedure's answer names.
pub struct Column {
    pub table: &'static str,
    pub name: &'static str,
    pub procedure: &'static str,
    /// Where in the answer the column is, past any lists.
    pub path: &'static [&'static str],
}

#[derive(Default)]
pub struct Warned(Mutex<HashSet<String>>);

impl Warned {
    fn first(&self, name: String) -> bool {
        let mut warned = hold(&self.0);
        if warned.contains(&name) {
            return false;
        }
        if warned.len() >= WARNED_MAX {
            warned.clear();
        }
        warned.insert(name)
    }
}

impl Column {
    /// The value, or nothing when it does not match, which is warned of once a row. What the
    /// caller shows in its place is not what the row holds: never write it back, and never decide
    /// access from it.
    pub fn read(&self, services: &Services, id: &str, value: &Value) -> Option<Value> {
        let Services {
            contract,
            warned,
            log,
            ..
        } = services;
        let read = contract
            .procedure(self.procedure)
            .and_then(|procedure| procedure.part(self.path, value));
        if read.is_none() && warned.first(format!("{}.{}:{id}", self.table, self.name)) {
            let fields = [
                ("table", self.table.into()),
                ("column", self.name.into()),
                ("id", id.into()),
            ];
            log.warn(
                "Stored JSON column does not match its schema; using the fallback",
                &fields,
            );
        }
        read
    }
}
