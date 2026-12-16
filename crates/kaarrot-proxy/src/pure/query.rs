pub fn get_param<'a>(query: Option<&'a str>, name: &str) -> Option<&'a str> {
    let query = query?;
    query.split('&').find_map(|pair| {
        let (key, value) = pair.split_once('=')?;
        (key == name).then_some(value)
    })
}

pub fn strip_param(path_and_query: &str, name: &str) -> String {
    let Some((path, query)) = path_and_query.split_once('?') else {
        return path_and_query.to_owned();
    };
    let kept: Vec<&str> = query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .filter(|pair| {
            let key = match pair.split_once('=') {
                Some((k, _)) => k,
                None => pair,
            };
            key != name
        })
        .collect();
    if kept.is_empty() {
        path.to_owned()
    } else {
        format!("{path}?{}", kept.join("&"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn get_param_finds_value() {
        assert_eq!(
            get_param(Some("a=1&kaarrot_login_token=abc&b=2"), "kaarrot_login_token"),
            Some("abc")
        );
    }

    #[test]
    fn get_param_none_when_absent() {
        assert_eq!(get_param(Some("a=1&b=2"), "kaarrot_login_token"), None);
    }

    #[test]
    fn get_param_none_when_no_query() {
        assert_eq!(get_param(None, "kaarrot_login_token"), None);
    }

    #[test]
    fn strip_param_removes_target_leaves_others_in_order() {
        assert_eq!(
            strip_param(
                "/wp-admin/?a=1&kaarrot_login_token=abc&b=2",
                "kaarrot_login_token"
            ),
            "/wp-admin/?a=1&b=2"
        );
    }

    #[test]
    fn strip_param_only_param_present_drops_question_mark() {
        assert_eq!(
            strip_param("/wp-admin/?kaarrot_login_token=abc", "kaarrot_login_token"),
            "/wp-admin/"
        );
    }

    #[test]
    fn strip_param_absent_is_a_no_op() {
        assert_eq!(
            strip_param("/wp-admin/?a=1", "kaarrot_login_token"),
            "/wp-admin/?a=1"
        );
    }

    #[test]
    fn strip_param_no_query_string_at_all() {
        assert_eq!(strip_param("/wp-admin/", "kaarrot_login_token"), "/wp-admin/");
    }

    #[test]
    fn strip_param_removes_all_occurrences() {
        assert_eq!(
            strip_param(
                "/wp-admin/?kaarrot_login_token=abc&x=1&kaarrot_login_token=def",
                "kaarrot_login_token"
            ),
            "/wp-admin/?x=1"
        );
    }

    #[test]
    fn strip_param_drops_empty_fragments_and_trailing_ampersand() {
        assert_eq!(
            strip_param("/wp-admin/?kaarrot_login_token=abc&", "kaarrot_login_token"),
            "/wp-admin/"
        );
        assert_eq!(
            strip_param("/wp-admin/?a=1&&kaarrot_login_token=abc", "kaarrot_login_token"),
            "/wp-admin/?a=1"
        );
    }

    #[test]
    fn strip_param_bare_key_with_no_equals_sign() {
        assert_eq!(
            strip_param("/wp-admin/?kaarrot_login_token", "kaarrot_login_token"),
            "/wp-admin/"
        );
        assert_eq!(
            strip_param("/wp-admin/?flag&a=1", "kaarrot_login_token"),
            "/wp-admin/?flag&a=1"
        );
    }
}
