//! Snowflake identifiers.

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;
use std::str::FromStr;

/// A Discord snowflake: a 64-bit id that encodes its creation timestamp.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Id(pub u64);

impl Id {
    pub const fn new(v: u64) -> Self {
        Id(v)
    }

    pub const fn is_zero(&self) -> bool {
        self.0 == 0
    }

    /// Milliseconds since the Unix epoch at which the object was created.
    pub const fn created_at_ms(&self) -> i64 {
        ((self.0 >> 22) + 1_420_070_400_000) as i64
    }

    /// Snowflake used by Discord when it needs a syntactically valid id.
    pub fn into_u64(self) -> u64 {
        self.0
    }
}

impl fmt::Display for Id {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl fmt::Debug for Id {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Id({})", self.0)
    }
}

impl From<u64> for Id {
    fn from(v: u64) -> Self {
        Id(v)
    }
}

impl FromStr for Id {
    type Err = crate::Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        s.trim()
            .parse::<u64>()
            .map(Id)
            .map_err(|_| crate::Error::Id(s.to_string()))
    }
}

impl Serialize for Id {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Id {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        // Discord sends ids as strings, but some endpoints use numbers.
        struct IdVisitor;

        impl<'de> serde::de::Visitor<'de> for IdVisitor {
            type Value = Id;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a snowflake string or unsigned 64-bit integer")
            }

            fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<Self::Value, E> {
                Ok(Id(v))
            }

            fn visit_i64<E: serde::de::Error>(self, v: i64) -> Result<Self::Value, E> {
                u64::try_from(v)
                    .map(Id)
                    .map_err(|_| E::custom("bad snowflake number"))
            }

            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
                v.parse::<u64>().map(Id).map_err(E::custom)
            }

            fn visit_borrowed_str<E: serde::de::Error>(
                self,
                v: &'de str,
            ) -> Result<Self::Value, E> {
                self.visit_str(v)
            }
        }

        d.deserialize_any(IdVisitor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deserializes_string_and_integer_snowflakes() {
        let from_str: Id = serde_json::from_str(r#""123456789012345678""#).unwrap();
        assert_eq!(from_str, Id(123_456_789_012_345_678));

        let from_num: Id = serde_json::from_str("123456789012345678").unwrap();
        assert_eq!(from_num, Id(123_456_789_012_345_678));

        let from_zero: Id = serde_json::from_str("0").unwrap();
        assert_eq!(from_zero, Id(0));

        let from_max: Id = serde_json::from_str(&format!("\"{}\"", u64::MAX)).unwrap();
        assert_eq!(from_max, Id(u64::MAX));
    }

    #[test]
    fn deserializes_borrowed_and_escaped_strings() {
        #[derive(Deserialize)]
        struct Wrapper {
            id: Id,
        }
        let w: Wrapper = serde_json::from_str(r#"{"id":"987654321"}"#).unwrap();
        assert_eq!(w.id, Id(987_654_321));

        // Escaped unicode digit triggers visit_string / visit_str path.
        let escaped: Id = serde_json::from_str(r#""\u0034\u0032""#).unwrap();
        assert_eq!(escaped, Id(42));
    }

    #[test]
    fn rejects_invalid_snowflakes() {
        assert!(serde_json::from_str::<Id>("-1").is_err());
        assert!(serde_json::from_str::<Id>(r#""""#).is_err());
        assert!(serde_json::from_str::<Id>(r#""not-a-number""#).is_err());
        assert!(serde_json::from_str::<Id>(r#""12.34""#).is_err());
        assert!(serde_json::from_str::<Id>("12.34").is_err());
        assert!(serde_json::from_str::<Id>("true").is_err());
        assert!(serde_json::from_str::<Id>("null").is_err());
        assert!(serde_json::from_str::<Id>("{}").is_err());
        assert!(serde_json::from_str::<Id>("[]").is_err());
    }
}
