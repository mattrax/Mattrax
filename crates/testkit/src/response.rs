//! Mattrax-specific assertions for ruse test responses.

use http::StatusCode;
use ruse::test::TestResponse;

/// Mattrax problem error assertions for [`TestResponse`].
pub trait TestResponseExt {
    /// Fail unless the response has `status` and a problem body with
    /// `"code": code`.
    #[track_caller]
    fn assert_error(self, status: StatusCode, code: &str) -> Self;

    /// The query parameter `key` of the redirect's `location`.
    #[track_caller]
    fn location_param(&self, key: &str) -> String;

    /// The `Set-Cookie` header of the `name` cookie this response sets.
    fn set_cookie(&self, name: &str) -> Option<&str>;

    /// The value of the `name` cookie this response sets.
    fn cookie(&self, name: &str) -> Option<String> {
        let (_, value) = self.set_cookie(name)?.split(';').next()?.split_once('=')?;
        Some(value.to_owned())
    }
}

impl TestResponseExt for TestResponse {
    #[track_caller]
    fn assert_error(self, status: StatusCode, code: &str) -> Self {
        let response = self.assert_status(status);
        let body = response.json_value();
        assert_eq!(
            body.get("code").and_then(|value| value.as_str()),
            Some(code),
            "{} {} returned the wrong error: {body}",
            response.method(),
            response.path()
        );
        response
    }

    #[track_caller]
    fn location_param(&self, key: &str) -> String {
        let location = self.header("location").expect("redirect location");
        url::Url::parse(location)
            .expect("redirect URL")
            .query_pairs()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.into_owned())
            .unwrap_or_else(|| panic!("{key} missing from {location}"))
    }

    fn set_cookie(&self, name: &str) -> Option<&str> {
        self.headers
            .get_all("set-cookie")
            .iter()
            .filter_map(|value| value.to_str().ok())
            .find(|value| value.starts_with(&format!("{name}=")))
    }
}
