//! AWS Signature Version 4 for S3 (header-based). Pure: the caller gives the time, so the
//! tests do not depend on the clock.

use secrecy::{ExposeSecret as _, SecretString};

use super::encode::{UtcStamp, hmac_sha256, percent_encode, sha256_hex};
use crate::common::to_hex;

/// What signs: the access key id, its secret and the region.
pub struct Credentials {
    pub access_key: String,
    pub secret_key: SecretString,
    pub region: String,
}

impl std::fmt::Debug for Credentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Credentials")
            .field("region", &self.region)
            .finish_non_exhaustive()
    }
}

/// The canonical query string: keys and values encoded, sorted by key.
#[must_use]
pub fn canonical_query(query: &[(String, String)]) -> String {
    let mut pairs: Vec<(String, String)> = query
        .iter()
        .map(|(k, v)| (percent_encode(k, false), percent_encode(v, false)))
        .collect();
    pairs.sort();
    pairs
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&")
}

/// Signs a request. `headers` must hold every header to sign (lower-case names), `host` and
/// `x-amz-content-sha256` included; `x-amz-date` is added. Returns the `Authorization` value
/// and the headers to send (the date included).
#[must_use]
pub fn sign(
    credentials: &Credentials,
    method: &str,
    encoded_path: &str,
    query: &[(String, String)],
    headers: &[(String, String)],
    payload_sha256: &str,
    at: UtcStamp,
) -> (String, Vec<(String, String)>) {
    let amz_date = at.amz();
    let mut all: Vec<(String, String)> = headers
        .iter()
        .map(|(k, v)| (k.to_ascii_lowercase(), v.trim().to_owned()))
        .collect();
    all.push(("x-amz-date".into(), amz_date.clone()));
    all.sort_by(|a, b| a.0.cmp(&b.0));
    let canonical_headers: String = all.iter().map(|(k, v)| format!("{k}:{v}\n")).collect();
    let signed_headers = all
        .iter()
        .map(|(k, _)| k.as_str())
        .collect::<Vec<_>>()
        .join(";");
    let canonical_request = format!(
        "{method}\n{encoded_path}\n{}\n{canonical_headers}\n{signed_headers}\n{payload_sha256}",
        canonical_query(query)
    );
    let scope = format!("{}/{}/s3/aws4_request", at.date(), credentials.region);
    let string_to_sign = format!(
        "AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{}",
        sha256_hex(canonical_request.as_bytes())
    );
    let k_secret = format!("AWS4{}", credentials.secret_key.expose_secret());
    let k_date = hmac_sha256(k_secret.as_bytes(), at.date().as_bytes());
    let k_region = hmac_sha256(&k_date, credentials.region.as_bytes());
    let k_service = hmac_sha256(&k_region, b"s3");
    let k_signing = hmac_sha256(&k_service, b"aws4_request");
    let signature = to_hex(&hmac_sha256(&k_signing, string_to_sign.as_bytes()));
    let authorization = format!(
        "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={signed_headers}, Signature={signature}",
        credentials.access_key
    );
    (authorization, all)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cloud::encode::EMPTY_SHA256;

    /// The "GET Object" example of the AWS documentation (Signature Version 4, header-based
    /// authentication).
    #[test]
    fn matches_the_aws_example() {
        let credentials = Credentials {
            access_key: "AKIAIOSFODNN7EXAMPLE".into(),
            secret_key: SecretString::from("wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY"),
            region: "us-east-1".into(),
        };
        let headers = vec![
            (
                "host".to_owned(),
                "examplebucket.s3.amazonaws.com".to_owned(),
            ),
            ("range".to_owned(), "bytes=0-9".to_owned()),
            ("x-amz-content-sha256".to_owned(), EMPTY_SHA256.to_owned()),
        ];
        let (authorization, sent) = sign(
            &credentials,
            "GET",
            "/test.txt",
            &[],
            &headers,
            EMPTY_SHA256,
            UtcStamp::from_unix(1_369_353_600),
        );
        assert_eq!(
            authorization,
            "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20130524/us-east-1/s3/aws4_request, \
             SignedHeaders=host;range;x-amz-content-sha256;x-amz-date, \
             Signature=f0e8bdb87c964420e857bd35b5d6ed310bd44f0170aba48dd91039c6036bdb41"
        );
        assert!(
            sent.iter()
                .any(|(k, v)| k == "x-amz-date" && v == "20130524T000000Z")
        );
    }

    #[test]
    fn queries_are_sorted_and_encoded() {
        let q = vec![
            ("uploads".to_owned(), String::new()),
            ("prefix".to_owned(), "a b/c".to_owned()),
        ];
        assert_eq!(canonical_query(&q), "prefix=a%20b%2Fc&uploads=");
    }
}
