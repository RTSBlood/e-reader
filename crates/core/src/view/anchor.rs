//! Positions in a document that survive any change of layout.

use serde::{Deserialize, Serialize};

/// A reading position.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Anchor {
    /// PDF and images: page, and fraction of its height at the top edge of the view.
    Fixed { page: u32, frac: f32 },
    /// EPUB: chapter, and position in characters in its text.
    Reflow { section: u32, offset: u32 },
}

impl Default for Anchor {
    fn default() -> Self {
        Anchor::Fixed { page: 0, frac: 0.0 }
    }
}

impl Anchor {
    /// Same anchor with the fraction kept in `[0, 1]` and finite.
    pub fn sanitized(self) -> Self {
        match self {
            Anchor::Fixed { page, frac } => {
                let frac = if frac.is_finite() {
                    frac.clamp(0.0, 1.0)
                } else {
                    0.0
                };
                Anchor::Fixed { page, frac }
            }
            reflow => reflow,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serializes_with_a_kind_tag() {
        let json = serde_json::to_string(&Anchor::Fixed { page: 3, frac: 0.5 }).unwrap();
        assert_eq!(json, r#"{"kind":"fixed","page":3,"frac":0.5}"#);
        let back: Anchor =
            serde_json::from_str(r#"{"kind":"reflow","section":2,"offset":40}"#).unwrap();
        assert_eq!(
            back,
            Anchor::Reflow {
                section: 2,
                offset: 40
            }
        );
    }

    #[test]
    fn sanitizes_fraction() {
        assert_eq!(
            Anchor::Fixed {
                page: 1,
                frac: f32::NAN
            }
            .sanitized(),
            Anchor::Fixed { page: 1, frac: 0.0 }
        );
        assert_eq!(
            Anchor::Fixed { page: 1, frac: 7.0 }.sanitized(),
            Anchor::Fixed { page: 1, frac: 1.0 }
        );
    }
}
