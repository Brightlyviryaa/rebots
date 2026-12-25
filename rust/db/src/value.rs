//! Values as they travel to and from Postgres.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bytes::BytesMut;
use postgres_types::{FromSql, IsNull, ToSql, Type, to_sql_checked};
use rakazo_core::logging::iso_timestamp;
use serde_json::Value;

use crate::text;

type SqlError = Box<dyn std::error::Error + Sync + Send>;

/// Milliseconds between 1970 and 2000, which Postgres counts from.
const POSTGRES_EPOCH: i64 = 946_684_800_000;

/// A moment as JavaScript's `Date` keeps it, in milliseconds since 1970. Columns hold it in UTC.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Timestamp(pub i64);

impl Timestamp {
    pub fn now() -> Self {
        let since = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        Self(i64::try_from(since.as_millis()).unwrap_or(i64::MAX))
    }

    /// `Date.prototype.toISOString`.
    pub fn iso(self) -> String {
        let distance = Duration::from_millis(self.0.unsigned_abs());
        let at = if self.0 < 0 {
            UNIX_EPOCH.checked_sub(distance)
        } else {
            UNIX_EPOCH.checked_add(distance)
        };
        iso_timestamp(at.unwrap_or(UNIX_EPOCH))
    }
}

impl FromSql<'_> for Timestamp {
    fn from_sql(kind: &Type, raw: &[u8]) -> Result<Self, SqlError> {
        let micros = i64::from_sql(kind, raw)?;
        // The two ends of the range mean infinity, which no `Date` holds.
        if micros == i64::MAX || micros == i64::MIN {
            return Err("an infinite timestamp has no date".into());
        }
        Ok(Self(
            micros.div_euclid(1_000).saturating_add(POSTGRES_EPOCH),
        ))
    }

    fn accepts(kind: &Type) -> bool {
        matches!(*kind, Type::TIMESTAMP | Type::TIMESTAMPTZ)
    }
}

impl ToSql for Timestamp {
    fn to_sql(&self, kind: &Type, out: &mut BytesMut) -> Result<IsNull, SqlError> {
        let micros = self
            .0
            .checked_sub(POSTGRES_EPOCH)
            .and_then(|millis| millis.checked_mul(1_000))
            .ok_or("the date is out of range")?;
        micros.to_sql(kind, out)
    }

    fn accepts(kind: &Type) -> bool {
        <Self as FromSql>::accepts(kind)
    }

    to_sql_checked!();
}

/// A value a statement can be given. Text and JSON are repaired on the way, as
/// `text-sanitization.ts` does for every write: Postgres refuses a whole statement over one NUL.
pub trait Param: Send + Sync {
    fn kind(&self) -> Type;
    fn encode(&self, out: &mut BytesMut) -> Result<IsNull, SqlError>;
}

/// A type whose values are all given to Postgres as one type, which a missing value needs too.
pub trait Column: Send + Sync {
    const KIND: Type;
    fn write(&self, out: &mut BytesMut) -> Result<IsNull, SqlError>;
}

impl<T: Column> Param for T {
    fn kind(&self) -> Type {
        T::KIND
    }

    fn encode(&self, out: &mut BytesMut) -> Result<IsNull, SqlError> {
        self.write(out)
    }
}

impl<T: Column> Column for Option<T> {
    const KIND: Type = T::KIND;

    fn write(&self, out: &mut BytesMut) -> Result<IsNull, SqlError> {
        match self {
            Some(value) => value.write(out),
            None => Ok(IsNull::Yes),
        }
    }
}

impl<T: Column + ?Sized> Column for &T {
    const KIND: Type = T::KIND;

    fn write(&self, out: &mut BytesMut) -> Result<IsNull, SqlError> {
        (**self).write(out)
    }
}

impl Column for str {
    const KIND: Type = Type::TEXT;

    fn write(&self, out: &mut BytesMut) -> Result<IsNull, SqlError> {
        text::stored(self).as_ref().to_sql(&Self::KIND, out)
    }
}

impl Column for String {
    const KIND: Type = Type::TEXT;

    fn write(&self, out: &mut BytesMut) -> Result<IsNull, SqlError> {
        self.as_str().write(out)
    }
}

/// Text for a column whose name says a person reads it as a name (see `text::is_name`).
pub struct Name<'a>(pub &'a str);

impl Column for Name<'_> {
    const KIND: Type = Type::TEXT;

    fn write(&self, out: &mut BytesMut) -> Result<IsNull, SqlError> {
        text::stored_name(self.0).as_ref().to_sql(&Self::KIND, out)
    }
}

impl Column for Value {
    const KIND: Type = Type::JSONB;

    fn write(&self, out: &mut BytesMut) -> Result<IsNull, SqlError> {
        text::stored_json(self).as_ref().to_sql(&Self::KIND, out)
    }
}

macro_rules! columns {
    ($($type:ty => $kind:ident),* $(,)?) => {
        $(impl Column for $type {
            const KIND: Type = Type::$kind;

            fn write(&self, out: &mut BytesMut) -> Result<IsNull, SqlError> {
                self.to_sql(&Self::KIND, out)
            }
        })*
    };
}

columns! {
    bool => BOOL,
    i32 => INT4,
    i64 => INT8,
    f64 => FLOAT8,
    Timestamp => TIMESTAMP,
    [u8] => BYTEA,
    Vec<u8> => BYTEA,
    [i32] => INT4_ARRAY,
    Vec<i32> => INT4_ARRAY,
    [Timestamp] => TIMESTAMP_ARRAY,
    Vec<Timestamp> => TIMESTAMP_ARRAY,
}

impl Column for [String] {
    const KIND: Type = Type::TEXT_ARRAY;

    fn write(&self, out: &mut BytesMut) -> Result<IsNull, SqlError> {
        let stored: Vec<_> = self.iter().map(|item| text::stored(item)).collect();
        stored.to_sql(&Self::KIND, out)
    }
}

impl Column for Vec<String> {
    const KIND: Type = Type::TEXT_ARRAY;

    fn write(&self, out: &mut BytesMut) -> Result<IsNull, SqlError> {
        self.as_slice().write(out)
    }
}

/// Hands a `Param` to the driver.
pub(crate) struct Bound<'a>(pub &'a dyn Param);

impl std::fmt::Debug for Bound<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}", self.0.kind())
    }
}

impl ToSql for Bound<'_> {
    fn to_sql(&self, _: &Type, out: &mut BytesMut) -> Result<IsNull, SqlError> {
        self.0.encode(out)
    }

    fn accepts(_: &Type) -> bool {
        true
    }

    to_sql_checked!();
}
