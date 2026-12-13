pub const TITLE_MIN: usize = 3;
pub const TITLE_MAX: usize = 200;
pub const DESCRIPTION_MIN: usize = 10;
pub const DESCRIPTION_MAX: usize = 5000;
pub const AUTHOR_NAME_MIN: usize = 1;
pub const AUTHOR_NAME_MAX: usize = 80;
pub const COMMENT_BODY_MIN: usize = 1;
pub const COMMENT_BODY_MAX: usize = 2000;

pub fn validate_len(value: &str, field: &str, min: usize, max: usize) -> Result<(), String> {
    let len = value.chars().count();
    if len < min {
        return Err(format!("{field} must be at least {min} characters"));
    }
    if len > max {
        return Err(format!("{field} must be at most {max} characters"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::validate_len;

    #[test]
    fn accepts_values_inside_inclusive_bounds() {
        assert_eq!(validate_len("abc", "Title", 3, 5), Ok(()));
        assert_eq!(validate_len("abcde", "Title", 3, 5), Ok(()));
    }

    #[test]
    fn rejects_values_below_minimum() {
        assert_eq!(
            validate_len("ab", "Title", 3, 5),
            Err("Title must be at least 3 characters".to_string())
        );
    }

    #[test]
    fn rejects_values_above_maximum() {
        assert_eq!(
            validate_len("abcdef", "Title", 3, 5),
            Err("Title must be at most 5 characters".to_string())
        );
    }

    #[test]
    fn counts_unicode_characters_instead_of_bytes() {
        assert_eq!(validate_len("éé", "Name", 2, 2), Ok(()));
    }
}
