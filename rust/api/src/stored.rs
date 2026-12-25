//! JSON columns read through the contract, so a row an older release or a bug wrote in another shape
//! is handled where it is read. Mirrors `packages/db/src/database/json-column.ts`.

use std::collections::HashSet;
use std::sync::Mutex;

use rakazo_contract::value::Value;
use rakazo_core::failure::Failure;
use rakazo_core::locks::hold;
use rakazo_core::logging::Level;

use crate::rpc::Services;

pub const MISMATCH: &str = "Stored JSON column does not match its schema; using the fallback";
const WARNED_MAX: usize = 1000;

/// A column whose shape a procedure's answer names.
pub struct Column {
    pub table: &'static str,
    pub name: &'static str,
    pub procedure: &'static str,
    /// Where in the answer the column is, past any lists.
    pub path: &'static [&'static str],
}

/// A column whose shape no procedure names, by the name `rust-contract-shapes.ts` gives it.
pub struct StoredShape<'a> {
    pub table: &'static str,
    pub name: &'static str,
    pub shape: &'a str,
}

impl StoredShape<'_> {
    /// Warns, once a row, that part of a value was left out where it is shown.
    pub fn warn(
        &self,
        services: &Services,
        id: &str,
        message: &str,
        dropped: Option<serde_json::Value>,
    ) {
        let Services { warned, log, .. } = services;
        if warned.first(format!("{}.{}:{id}", self.table, self.name)) {
            let mut fields = vec![
                ("table", self.table.into()),
                ("column", self.name.into()),
                ("id", id.into()),
            ];
            fields.extend(dropped.map(|dropped| ("dropped", dropped)));
            log.warn(message, &fields);
        }
    }

    pub fn read(&self, services: &Services, value: &Value) -> Option<Value> {
        services.contract.shape(self.shape, value).ok()
    }

    /// The failure of what cannot go on without the value.
    pub fn refused(&self, id: &str) -> Failure {
        let Self { table, name, .. } = self;
        Failure::new(format!(
            "Stored {table}.{name} of row {id} does not match its schema"
        ))
    }

    /// Reports, once a row, a value its reader worked around: the row is left out so the work
    /// around it goes on, and someone has to repair it.
    pub fn report(&self, services: &Services, id: &str, message: &str) {
        if services
            .warned
            .first(format!("{}.{}:{id}", self.table, self.name))
        {
            let fields = [
                ("table", self.table.into()),
                ("column", self.name.into()),
                ("id", id.into()),
            ];
            services.log.emit(Level::Error, message, None, &fields);
        }
    }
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
    /// Reads what nothing goes on without.
    pub fn required(&self, services: &Services, id: &str, value: &Value) -> Result<Value, Failure> {
        let Self { table, name, .. } = self;
        let shape = services.contract.procedure(self.procedure);
        let read = shape.and_then(|shape| shape.part(self.path, value));
        let message = || format!("Stored {table}.{name} of row {id} does not match its schema");
        read.ok_or_else(|| Failure::new(message()))
    }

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
            log.warn(MISMATCH, &fields);
        }
        read
    }
}
