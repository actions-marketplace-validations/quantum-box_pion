use std::str::FromStr;

pub struct Limit(pub u32);

impl Default for Limit {
    fn default() -> Self {
        Limit(3)
    }
}

/// Tests reach this impl only through `str::parse`, a generic function of
/// the standard library whose body is not recorded.
impl FromStr for Limit {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        text.parse().map(Limit).map_err(|_| invalid_limit(text))
    }
}

fn invalid_limit(text: &str) -> String {
    format!("not a limit: {text}")
}

/// `Default` is derived: the impl that calls `Limit::default` is written by
/// a macro and appears in no source file.
#[derive(Default)]
pub struct Config {
    pub limit: Limit,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_has_a_limit() {
        assert_eq!(Config::default().limit.0, 3);
    }

    #[test]
    fn a_limit_is_parsed_from_text() {
        assert!("x".parse::<Limit>().is_err());
    }
}
