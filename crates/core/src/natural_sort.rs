//! Natural order: `page2` before `page10`, case-insensitive.

use std::cmp::Ordering;

/// Compares two strings, treating runs of ASCII digits as numbers.
pub fn compare(a: &str, b: &str) -> Ordering {
    let mut a_chars = a.chars().peekable();
    let mut b_chars = b.chars().peekable();
    loop {
        match (a_chars.peek().copied(), b_chars.peek().copied()) {
            (None, None) => return a.cmp(b),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let left = take_digits(&mut a_chars);
                let right = take_digits(&mut b_chars);
                let order = compare_numbers(&left, &right);
                if order != Ordering::Equal {
                    return order;
                }
            }
            (Some(x), Some(y)) => {
                let order = fold(x).cmp(&fold(y));
                if order != Ordering::Equal {
                    return order;
                }
                a_chars.next();
                b_chars.next();
            }
        }
    }
}

fn take_digits(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> String {
    let mut digits = String::new();
    while let Some(c) = chars.peek().copied().filter(char::is_ascii_digit) {
        digits.push(c);
        chars.next();
    }
    digits
}

/// Compares digit strings of any length by value, then by leading zeros.
fn compare_numbers(a: &str, b: &str) -> Ordering {
    let a_trim = a.trim_start_matches('0');
    let b_trim = b.trim_start_matches('0');
    a_trim
        .len()
        .cmp(&b_trim.len())
        .then_with(|| a_trim.cmp(b_trim))
        .then_with(|| a.len().cmp(&b.len()))
}

fn fold(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sorted(mut items: Vec<&str>) -> Vec<&str> {
        items.sort_by(|a, b| compare(a, b));
        items
    }

    #[test]
    fn numbers_compare_by_value() {
        assert_eq!(
            sorted(vec!["page10.jpg", "page2.jpg", "Page1.jpg", "page01.jpg"]),
            vec!["Page1.jpg", "page01.jpg", "page2.jpg", "page10.jpg"]
        );
    }

    #[test]
    fn handles_huge_numbers_and_paths() {
        assert_eq!(
            sorted(vec![
                "a/99999999999999999999999",
                "a/100000000000000000000000",
                "a/7"
            ]),
            vec![
                "a/7",
                "a/99999999999999999999999",
                "a/100000000000000000000000"
            ]
        );
        assert_eq!(
            sorted(vec!["ch2/p1", "ch10/p1", "ch1/p2"]),
            vec!["ch1/p2", "ch2/p1", "ch10/p1"]
        );
    }

    #[test]
    fn is_a_total_order() {
        assert_eq!(compare("abc", "ABC"), "abc".cmp("ABC"));
        assert_eq!(compare("a", "a"), Ordering::Equal);
        assert_eq!(compare("a", "a1"), Ordering::Less);
    }
}
