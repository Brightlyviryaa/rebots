//! Columns with what they are to hold, for a write whose columns are only known when it runs.

use crate::value::Param;

#[derive(Default)]
pub struct Columns(Vec<(&'static str, Box<dyn Param>)>);

impl Columns {
    pub fn set(&mut self, column: &'static str, value: impl Param + 'static) {
        self.0.push((column, Box::new(value)));
    }

    pub fn set_given(&mut self, column: &'static str, value: Option<impl Param + 'static>) {
        if let Some(value) = value {
            self.set(column, value);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// `"name" = $3, "color" = $4`, where `first` is the number of the first parameter.
    pub fn assigned(&self, first: usize) -> String {
        let columns = self.0.iter().zip(first..);
        let columns: Vec<_> = columns
            .map(|((column, _), at)| format!(r#""{column}" = ${at}"#))
            .collect();
        columns.join(", ")
    }

    /// `, "name", "color"` and `, $3, $4`: further columns of a new row and their values.
    pub fn added(&self, first: usize) -> (String, String) {
        let columns = self.0.iter().zip(first..);
        columns
            .map(|((column, _), at)| (format!(r#", "{column}""#), format!(", ${at}")))
            .unzip()
    }

    /// Further conditions that each column of `row` still holds the value.
    pub fn held(&self, row: &str, first: usize) -> String {
        let columns = self.0.iter().zip(first..);
        columns
            .map(|((column, _), at)| format!(r#" AND {row}."{column}" IS NOT DISTINCT FROM ${at}"#))
            .collect()
    }

    pub fn params(&self) -> impl Iterator<Item = &dyn Param> {
        self.0.iter().map(|(_, value)| &**value as &dyn Param)
    }
}
