use crate::sha1::{BLOCK, DIGEST, Sha1};

const INNER_PAD: u8 = 0x36;
const OUTER_PAD: u8 = 0x5c;

/// HMAC (RFC 2104) with SHA-1.
#[derive(Clone)]
pub(crate) struct HmacSha1 {
    inner: Sha1,
    outer: Sha1,
}

impl HmacSha1 {
    pub(crate) fn new(key: &[u8]) -> Self {
        let mut block = [0; BLOCK];
        if key.len() > BLOCK {
            let mut sha1 = Sha1::new();
            sha1.update(key);
            block[..DIGEST].copy_from_slice(&sha1.finish());
        } else {
            block[..key.len()].copy_from_slice(key);
        }
        let padded = |pad: u8| {
            let mut sha1 = Sha1::new();
            sha1.update(&block.map(|byte| byte ^ pad));
            sha1
        };
        Self {
            inner: padded(INNER_PAD),
            outer: padded(OUTER_PAD),
        }
    }

    pub(crate) fn update(&mut self, bytes: &[u8]) {
        self.inner.update(bytes);
    }

    pub(crate) fn finish(mut self) -> [u8; DIGEST] {
        self.outer.update(&self.inner.finish());
        self.outer.finish()
    }
}

/// PBKDF2 (RFC 8018, section 5.2).
pub(crate) fn derive_key(password: &HmacSha1, salt: &[u8], rounds: u32, key: &mut [u8]) {
    for (number, part) in (1..).zip(key.chunks_mut(DIGEST)) {
        let block = derive_block(password, salt, rounds, number);
        part.copy_from_slice(&block[..part.len()]);
    }
}

/// The function F of PBKDF2 (RFC 8018, section 5.2).
pub(crate) fn derive_block(
    password: &HmacSha1,
    salt: &[u8],
    rounds: u32,
    number: u32,
) -> [u8; DIGEST] {
    let mut hmac = password.clone();
    hmac.update(salt);
    hmac.update(&number.to_be_bytes());
    let mut last = hmac.finish();
    let mut block = last;
    for _ in 1..rounds {
        let mut hmac = password.clone();
        hmac.update(&last);
        last = hmac.finish();
        for (byte, last) in block.iter_mut().zip(last) {
            *byte ^= last;
        }
    }
    block
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    #[test]
    fn matches_the_vectors_of_rfc_2202() {
        let counting: Vec<u8> = (1..=25).collect();
        for (case, key, data, expected) in [
            (
                1,
                &[0x0b; 20][..],
                &b"Hi There"[..],
                "b617318655057264e28bc0b6fb378c8ef146be00",
            ),
            (
                2,
                b"Jefe",
                b"what do ya want for nothing?",
                "effcdf6ae5eb2fa2d27416d5f184df9c259a7c79",
            ),
            (
                3,
                &[0xaa; 20],
                &[0xdd; 50],
                "125d7342b9ac11cd91a39af48aa17b4f63f175d3",
            ),
            (
                4,
                &counting,
                &[0xcd; 50],
                "4c9007f4026250c6bc8414f9bf50c86c2d7235da",
            ),
            (
                5,
                &[0x0c; 20],
                b"Test With Truncation",
                "4c1a03424b55e07fe7f27be1d58bb9324a9a5a04",
            ),
            (
                6,
                &[0xaa; 80],
                b"Test Using Larger Than Block-Size Key - Hash Key First",
                "aa4ae5e15272d00e95705637ce8a3b55ed402112",
            ),
            (
                7,
                &[0xaa; 80],
                b"Test Using Larger Than Block-Size Key and Larger Than One Block-Size Data",
                "e8e99d0f45237d786d6bbaa7965c7808bbff1a91",
            ),
        ] {
            let mut hmac = HmacSha1::new(key);
            hmac.update(data);
            assert_eq!(hex(&hmac.finish()), expected, "case {case}");
        }
    }

    #[test]
    fn derives_the_keys_of_rfc_6070() {
        for (password, salt, rounds, expected) in [
            (
                &b"password"[..],
                &b"salt"[..],
                1,
                "0c60c80f961f0e71f3a9b524af6012062fe037a6",
            ),
            (
                b"password",
                b"salt",
                2,
                "ea6c014dc72d6f8ccd1ed92ace1d41f0d8de8957",
            ),
            (
                b"password",
                b"salt",
                4096,
                "4b007901b765489abead49d926f721d065a429c1",
            ),
            (
                b"passwordPASSWORDpassword",
                b"saltSALTsaltSALTsaltSALTsaltSALTsalt",
                4096,
                "3d2eec4fe41c849b80c8d83662c0e44a8b291a964cf2f07038",
            ),
            (
                b"pass\0word",
                b"sa\0lt",
                4096,
                "56fa6aa75548099dcc37d7f03425e0c3",
            ),
        ] {
            let mut key = vec![0; expected.len() / 2];
            derive_key(&HmacSha1::new(password), salt, rounds, &mut key);
            assert_eq!(hex(&key), expected);
        }
    }
}
