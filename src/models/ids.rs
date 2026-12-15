//! Numeric row keys and UUIDv7 identities.

/// Permanent entity IDs and session addresses share a wire format but cannot
/// be interchanged in Rust. Keep the 128 bits in UUID network byte order.
#[macro_export]
macro_rules! define_uuid_id {
    ($name:ident) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(pub u128);

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                uuid::Uuid::from_u128(self.0).hyphenated().fmt(f)
            }
        }

        impl std::str::FromStr for $name {
            type Err = &'static str;

            fn from_str(s: &str) -> Result<Self, Self::Err> {
                const INVALID: &str = concat!(
                    "expected a full lowercase hyphenated UUIDv7 for ",
                    stringify!($name)
                );
                let id = uuid::Uuid::try_parse(s).map_err(|_| INVALID)?;
                if id.get_version_num() != 7
                    || id.get_variant() != uuid::Variant::RFC4122
                    || id
                        .hyphenated()
                        .encode_lower(&mut uuid::Uuid::encode_buffer())
                        != s
                {
                    return Err(INVALID);
                }
                Ok(Self(id.as_u128()))
            }
        }

        impl serde::Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.collect_str(self)
            }
        }

        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                <String as serde::Deserialize>::deserialize(deserializer)?
                    .parse()
                    .map_err(serde::de::Error::custom)
            }
        }
    };
}

define_uuid_id!(DispatchSessionId);

/// Generate a zero-cost i64 newtype with Display, From/Into<i64>, FromStr,
/// Serialize/Deserialize, and basic unit tests.
#[macro_export]
macro_rules! define_id_newtype {
    ($(#[$attr:meta])* $name:ident, $test_mod:ident) => {
        $(#[$attr])*
        // `Ord` is derived (by numeric value) so an id can key an ordered
        // set — e.g. `EpicFoldState`'s `(TaskStatus, EpicId)` pairs need a
        // stable serialisation order, on the same reasoning as `TaskStatus`'s
        // own `Ord` derive.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        pub struct $name(pub i64);

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                write!(f, "{}", self.0)
            }
        }

        impl From<i64> for $name {
            fn from(v: i64) -> Self {
                $name(v)
            }
        }

        impl From<$name> for i64 {
            fn from(id: $name) -> Self {
                id.0
            }
        }

        impl std::str::FromStr for $name {
            type Err = std::num::ParseIntError;
            fn from_str(s: &str) -> Result<Self, Self::Err> {
                s.parse::<i64>().map($name)
            }
        }

        #[cfg(test)]
        mod $test_mod {
            use super::$name;

            #[test]
            fn display() {
                assert_eq!($name(42).to_string(), "42");
            }

            #[test]
            fn copy_eq_hash() {
                let a = $name(1);
                let b = a;
                assert_eq!(a, b);
                let mut set = std::collections::HashSet::new();
                set.insert(a);
                assert!(set.contains(&b));
            }

            #[test]
            fn debug_contains_value() {
                assert!(format!("{:?}", $name(7)).contains("7"));
            }

            #[test]
            fn from_into_i64() {
                let id = $name::from(5i64);
                let raw: i64 = id.into();
                assert_eq!(raw, 5);
            }
        }
    };
}

#[cfg(test)]
mod permanent_identity {
    use crate::models::{EpicId, TaskId};

    const KEY: &str = "0194ed5b-f38a-71a7-93fe-7d246f201bae";

    #[test]
    fn canonical_uuid_round_trips_as_text() {
        let task = KEY.parse::<TaskId>().unwrap();
        let epic = KEY.parse::<EpicId>().unwrap();
        assert_eq!(task.to_string(), KEY);
        assert_eq!(epic.to_string(), KEY);
        assert_eq!(serde_json::to_value(task).unwrap(), KEY);
        assert_eq!(serde_json::to_value(epic).unwrap(), KEY);
        assert_eq!(serde_json::from_value::<TaskId>(KEY.into()).unwrap(), task);
        assert_eq!(serde_json::from_value::<EpicId>(KEY.into()).unwrap(), epic);
    }

    #[test]
    fn required_ids_reject_numbers_names_abbreviations_and_noncanonical_uuids() {
        for input in [
            "",
            "42",
            "agent",
            "6f201bae",
            &KEY.to_uppercase(),
            &KEY.replace('-', ""),
            &KEY.replace("-71", "-41"),
            &KEY.replace("-93", "-03"),
            &format!(" {KEY}"),
        ] {
            assert!(input.parse::<TaskId>().is_err(), "{input}");
            assert!(input.parse::<EpicId>().is_err(), "{input}");
            assert!(serde_json::from_value::<TaskId>(input.into()).is_err());
            assert!(serde_json::from_value::<EpicId>(input.into()).is_err());
        }
        for input in [serde_json::Value::Null, 42.into()] {
            assert!(serde_json::from_value::<TaskId>(input.clone()).is_err());
            assert!(serde_json::from_value::<EpicId>(input).is_err());
        }
    }
}
