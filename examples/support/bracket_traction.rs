//! The example owns the wall method selector and the corresponding CSV labels.
//! Strip runs carry the split count even where the local stencil falls back.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WallMethod {
    #[default]
    Full,
    Planar,
    Averaged,
    Strips(usize),
    EdgeStrips(usize),
    Tapered(usize),
}

pub const STRIP_COLUMN: &str = ",wall_strips";

pub fn subdivisions(text: &str) -> Option<usize> {
    text.parse().ok().filter(|n| (2..=32).contains(n))
}

impl WallMethod {
    pub fn select(&mut self, arg: &str, nested: bool) -> Result<bool, &'static str> {
        let next = if arg == "--planar-traction" {
            Self::Planar
        } else if arg == "--averaged-traction" {
            Self::Averaged
        } else if let Some(value) = arg.strip_prefix("--wall-strips=") {
            if nested {
                return Err("--wall-strips requires uniform");
            }
            Self::Strips(
                subdivisions(value).ok_or("expected --wall-strips=N with 2 to 32 subdivisions")?,
            )
        } else if let Some(value) = arg.strip_prefix("--edge-strips=") {
            if nested {
                return Err("--edge-strips requires uniform");
            }
            Self::EdgeStrips(
                subdivisions(value).ok_or("expected --edge-strips=N with 2 to 32 subdivisions")?,
            )
        } else if let Some(value) = arg.strip_prefix("--tapered-strips=") {
            if nested {
                return Err("--tapered-strips requires uniform");
            }
            Self::Tapered(
                subdivisions(value)
                    .ok_or("expected --tapered-strips=N with 2 to 32 subdivisions")?,
            )
        } else {
            return Ok(false);
        };
        match (*self, next) {
            (Self::Full, _) => *self = next,
            (Self::Planar, Self::Planar) => return Err("duplicate --planar-traction"),
            (Self::Averaged, Self::Averaged) => return Err("duplicate --averaged-traction"),
            (Self::Strips(_), Self::Strips(_)) => return Err("duplicate --wall-strips"),
            (Self::Tapered(_), Self::Tapered(_)) => return Err("duplicate --tapered-strips"),
            (Self::EdgeStrips(_), Self::EdgeStrips(_)) => return Err("duplicate --edge-strips"),
            _ => {
                return Err(
                    "choose only one of --planar-traction, --averaged-traction, --wall-strips, --edge-strips and --tapered-strips",
                );
            }
        }
        Ok(true)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Full => "full-cell",
            Self::Planar => "planar",
            Self::Averaged => super::cut_wall::AVERAGED_METHOD,
            Self::Strips(_) => "strip",
            Self::EdgeStrips(_) => "edge-strip",
            Self::Tapered(_) => "tapered-strip",
        }
    }

    pub fn strip_count(self) -> Option<usize> {
        match self {
            Self::Strips(n) | Self::EdgeStrips(n) | Self::Tapered(n) => Some(n),
            Self::Full | Self::Planar | Self::Averaged => None,
        }
    }

    // Keep the existing numeric flag on old ledgers. Its name is deliberately
    // absent from strip and averaged ledgers to avoid ambiguous controls.
    pub fn budget_field(self) -> (&'static str, usize) {
        match self {
            Self::Full => ("planar", 0),
            Self::Planar => ("planar", 1),
            Self::Averaged => ("averaged", 1),
            Self::Strips(n) | Self::EdgeStrips(n) | Self::Tapered(n) => ("wall_strips", n),
        }
    }

    pub fn csv_suffix(self) -> (&'static str, String) {
        match self.strip_count() {
            Some(n) => (STRIP_COLUMN, format!(",{n}")),
            None => ("", String::new()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn averaged_traction_is_distinct_and_excludes_other_wall_methods() {
        let flag = "--averaged-traction";
        for nested in [false, true] {
            let mut method = WallMethod::default();
            assert!(method.select(flag, nested).unwrap());
            assert_eq!(method, WallMethod::Averaged);
            assert_eq!(method.label(), "average");
            assert_eq!(method.strip_count(), None);
            assert_eq!(method.csv_suffix(), ("", String::new()));
            assert_eq!(method.budget_field(), ("averaged", 1));
            assert_eq!(
                method.select(flag, nested),
                Err("duplicate --averaged-traction")
            );
        }
        for other in ["--planar-traction", "--wall-strips=4", "--edge-strips=4"] {
            for (first, second) in [(flag, other), (other, flag)] {
                let mut method = WallMethod::default();
                assert!(method.select(first, false).unwrap());
                let original = method;
                assert_eq!(
                    method.select(second, false),
                    Err(
                        "choose only one of --planar-traction, --averaged-traction, --wall-strips, --edge-strips and --tapered-strips"
                    )
                );
                assert_eq!(method, original);
            }
        }
    }

    #[test]
    fn strip_count_and_wall_modes_are_unambiguous_before_loading_the_mesh() {
        for value in ["", "0", "1", "33", "-2", "3.5", "1e2", "NaN", "9,9", "3 "] {
            let mut wall = WallMethod::default();
            assert!(
                wall.select(&format!("--wall-strips={value}"), false)
                    .is_err()
            );
            assert_eq!(wall, WallMethod::Full);
        }
        let mut wall = WallMethod::default();
        assert!(!wall.select("--inlet=.1", false).unwrap());
        assert!(wall.select("--wall-strips=2", true).is_err());
        assert_eq!(wall.budget_field(), ("planar", 0));
        assert!(wall.select("--planar-traction", true).unwrap());
        assert!(wall.select("--wall-strips=2", false).is_err());
        assert_eq!(wall.budget_field(), ("planar", 1));
        assert_eq!(wall.csv_suffix(), ("", String::new()));
        for n in [2, 8, 32] {
            for (option, expected) in [
                ("--wall-strips", WallMethod::Strips(n)),
                ("--edge-strips", WallMethod::EdgeStrips(n)),
                ("--tapered-strips", WallMethod::Tapered(n)),
            ] {
                let mut method = WallMethod::default();
                assert!(method.select(&format!("{option}={n}"), false).unwrap());
                for duplicate in [
                    "--tapered-strips=4",
                    "--wall-strips=4",
                    "--edge-strips=4",
                    "--planar-traction",
                ] {
                    assert!(method.select(duplicate, false).is_err());
                }
                assert_eq!(method, expected);
                assert_eq!(method.budget_field(), ("wall_strips", n));
                assert_eq!(method.csv_suffix(), (",wall_strips", format!(",{n}")));
            }
        }
    }
}
