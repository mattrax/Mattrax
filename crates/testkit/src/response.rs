//! Mattrax-specific assertions for ruse test responses.

use http::StatusCode;
use ruse::test::TestResponse;

/// Mattrax problem error assertions for [`TestResponse`].
pub trait TestResponseExt {
    /// Fail unless the response has `status` and a problem body with
    /// `"code": code`.
    #[track_caller]
    fn assert_error(self, status: StatusCode, code: &str) -> Self;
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
}
