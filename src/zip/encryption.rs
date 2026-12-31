use super::extra::AesField;
use crate::aes::{self, Aes};
use crate::crc32;
use crate::hmac::{HmacSha1, derive_block, derive_key};
use crate::sha1::DIGEST;

/// The encryption header of ZipCrypto (APPNOTE, section 6.1.3).
const HEADER: usize = 12;

const CHECK_VALUE: usize = 2;
const DERIVATION_ROUNDS: u32 = 1000;

pub(super) const AUTHENTICATION_CODE: usize = 10;

const WITHOUT_CHECKSUM: u16 = 2;

#[derive(Clone, Copy)]
pub(super) enum Encryption {
    ZipCrypto,
    Aes {
        key_length: usize,
        has_checksum: bool,
    },
}

impl Encryption {
    pub(super) fn aes(field: &AesField) -> Option<Self> {
        let key_length = match field.strength {
            1 => 16,
            2 => 24,
            3 => 32,
            _ => return None,
        };
        let is_known = matches!(field.version, 1 | 2) && field.vendor == *b"AE";
        is_known.then_some(Self::Aes {
            key_length,
            has_checksum: field.version != WITHOUT_CHECKSUM,
        })
    }

    pub(super) fn has_checksum(self) -> bool {
        match self {
            Self::ZipCrypto => true,
            Self::Aes { has_checksum, .. } => has_checksum,
        }
    }

    pub(super) fn start_length(self) -> usize {
        match self {
            Self::ZipCrypto => HEADER,
            Self::Aes { key_length, .. } => key_length / 2 + CHECK_VALUE,
        }
    }

    pub(super) fn end_length(self) -> usize {
        match self {
            Self::ZipCrypto => 0,
            Self::Aes { .. } => AUTHENTICATION_CODE,
        }
    }

    pub(super) fn fits(self, password: &Password, mut start: Vec<u8>, check_byte: u8) -> bool {
        match self {
            Self::ZipCrypto => {
                let mut keys = password.keys;
                keys.decrypt(&mut start);
                start.last() == Some(&check_byte)
            }
            Self::Aes { key_length, .. } => {
                let (salt, check_value) = start.split_at(key_length / 2);
                let keys = 2 * key_length;
                let number = (keys / DIGEST + 1) as u32;
                let block = derive_block(&password.derivation, salt, DERIVATION_ROUNDS, number);
                block[keys % DIGEST..].starts_with(check_value)
            }
        }
    }

    pub(super) fn cipher(self, password: &Password, mut start: Vec<u8>) -> Cipher {
        match self {
            Self::ZipCrypto => {
                let mut keys = password.keys;
                keys.decrypt(&mut start);
                Cipher::ZipCrypto(keys)
            }
            Self::Aes { key_length, .. } => {
                let mut derived = vec![0; 2 * key_length];
                let salt = &start[..key_length / 2];
                derive_key(&password.derivation, salt, DERIVATION_ROUNDS, &mut derived);
                let (encryption, authentication) = derived.split_at(key_length);
                Cipher::Aes(Box::new(AesContent::new(encryption, authentication)))
            }
        }
    }
}

pub(super) struct Password {
    keys: Keys,
    derivation: HmacSha1,
}

impl Password {
    pub(super) fn new(password: &[u8]) -> Self {
        let mut keys = Keys([305_419_896, 591_751_049, 878_082_192]);
        for &byte in password {
            keys.update(byte);
        }
        Self {
            keys,
            derivation: HmacSha1::new(password),
        }
    }
}

pub(super) enum Cipher {
    ZipCrypto(Keys),
    Aes(Box<AesContent>),
}

impl Cipher {
    pub(super) fn decrypt(&mut self, bytes: &mut [u8]) {
        match self {
            Self::ZipCrypto(keys) => keys.decrypt(bytes),
            Self::Aes(content) => content.decrypt(bytes),
        }
    }

    pub(super) fn authentication_code(self) -> Option<[u8; AUTHENTICATION_CODE]> {
        match self {
            Self::ZipCrypto(_) => None,
            Self::Aes(content) => {
                let digest = content.authentication.finish();
                Some(std::array::from_fn(|at| digest[at]))
            }
        }
    }
}

/// The keys of ZipCrypto (APPNOTE, section 6.1.5).
#[derive(Clone, Copy)]
pub(super) struct Keys([u32; 3]);

impl Keys {
    fn update(&mut self, byte: u8) {
        let [first, second, third] = &mut self.0;
        *first = crc32::step(*first, byte);
        *second = (second.wrapping_add(*first & 0xff))
            .wrapping_mul(134_775_813)
            .wrapping_add(1);
        *third = crc32::step(*third, (*second >> 24) as u8);
    }

    fn mask(&self) -> u8 {
        let mask = self.0[2] as u16 | 2;
        (mask.wrapping_mul(mask ^ 1) >> 8) as u8
    }

    fn decrypt(&mut self, bytes: &mut [u8]) {
        for byte in bytes {
            *byte ^= self.mask();
            self.update(*byte);
        }
    }
}

pub(super) struct AesContent {
    aes: Aes,
    counter: u128,
    key_stream: [u8; aes::BLOCK],
    used: usize,
    authentication: HmacSha1,
}

impl AesContent {
    fn new(encryption: &[u8], authentication: &[u8]) -> Self {
        Self {
            aes: Aes::new(encryption),
            counter: 0,
            key_stream: [0; aes::BLOCK],
            used: aes::BLOCK,
            authentication: HmacSha1::new(authentication),
        }
    }

    fn decrypt(&mut self, bytes: &mut [u8]) {
        self.authentication.update(bytes);
        let started = bytes.len().min(aes::BLOCK - self.used);
        let (started, rest) = bytes.split_at_mut(started);
        combine(started, &self.key_stream[self.used..]);
        self.used += started.len();
        for block in rest.chunks_mut(aes::BLOCK) {
            self.counter += 1;
            self.key_stream = self.aes.encrypt(self.counter.to_le_bytes());
            combine(block, &self.key_stream);
            self.used = block.len();
        }
    }
}

fn combine(bytes: &mut [u8], key_stream: &[u8]) {
    for (byte, key) in bytes.iter_mut().zip(key_stream) {
        *byte ^= key;
    }
}

#[cfg(fuzzing)]
pub(crate) fn encrypt(strength: u8, password: &[u8], check_byte: u8, content: &[u8]) -> Vec<u8> {
    let encryption = Encryption::aes(&AesField {
        version: 1,
        vendor: *b"AE",
        strength,
        method: 0,
    });
    let password = Password::new(password);
    let Some(Encryption::Aes { key_length, .. }) = encryption else {
        let mut keys = password.keys;
        let header = [[0; HEADER - 1].as_slice(), &[check_byte]].concat();
        let encrypt = |&byte: &u8| {
            let encrypted = byte ^ keys.mask();
            keys.update(byte);
            encrypted
        };
        return header.iter().chain(content).map(encrypt).collect();
    };
    let salt = vec![0; key_length / 2];
    let mut derived = vec![0; 2 * key_length + CHECK_VALUE];
    derive_key(&password.derivation, &salt, DERIVATION_ROUNDS, &mut derived);
    let (keys, check_value) = derived.split_at(2 * key_length);
    let (encryption, authentication) = keys.split_at(key_length);
    let mut data = content.to_vec();
    AesContent::new(encryption, authentication).decrypt(&mut data);
    let mut authentication = HmacSha1::new(authentication);
    authentication.update(&data);
    let code = &authentication.finish()[..AUTHENTICATION_CODE];
    [&salt, check_value, &data, code].concat()
}
