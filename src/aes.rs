pub(crate) const BLOCK: usize = 16;

const MOST_ROUNDS: usize = 14;

const SUBSTITUTES: [u8; 256] = substitutes();

/// SBOX() and MIXCOLUMNS() of FIPS 197, section 5.1, for a byte of the first row.
static MIXED: [u32; 256] = mixed();

/// XTIMES() of FIPS 197, section 4.2.
const fn double(byte: u8) -> u8 {
    (byte << 1) ^ if byte & 0x80 == 0 { 0 } else { 0x1b }
}

const fn multiply(mut a: u8, mut b: u8) -> u8 {
    let mut product = 0;
    while b != 0 {
        if b & 1 != 0 {
            product ^= a;
        }
        a = double(a);
        b >>= 1;
    }
    product
}

/// SBOX() of FIPS 197, section 5.1.1.
const fn substitutes() -> [u8; 256] {
    let mut substitutes = [0; 256];
    let mut byte = 0;
    while byte < 256 {
        let mut inverse = 1;
        let mut power = 0;
        while power < 254 {
            inverse = multiply(inverse, byte as u8);
            power += 1;
        }
        substitutes[byte] = inverse
            ^ inverse.rotate_left(1)
            ^ inverse.rotate_left(2)
            ^ inverse.rotate_left(3)
            ^ inverse.rotate_left(4)
            ^ 0x63;
        byte += 1;
    }
    substitutes
}

const fn mixed() -> [u32; 256] {
    let mut mixed = [0; 256];
    let mut byte = 0;
    while byte < 256 {
        let once = SUBSTITUTES[byte];
        let twice = double(once);
        mixed[byte] = u32::from_be_bytes([twice, once, once, twice ^ once]);
        byte += 1;
    }
    mixed
}

/// CIPHER() of FIPS 197, section 5.1.
pub(crate) struct Aes {
    round_keys: [[u32; 4]; MOST_ROUNDS + 1],
    rounds: usize,
}

impl Aes {
    /// KEYEXPANSION() of FIPS 197, section 5.2.
    pub(crate) fn new(key: &[u8]) -> Self {
        let key_words = key.len() / 4;
        let mut words = [0; 4 * (MOST_ROUNDS + 1)];
        for (word, bytes) in words.iter_mut().zip(key.chunks_exact(4)) {
            *word = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        }
        let mut constant = 1;
        for i in key_words..words.len() {
            let mut word = words[i - 1];
            if i % key_words == 0 {
                word = substitute(word.rotate_left(8)) ^ u32::from(constant) << 24;
                constant = double(constant);
            } else if key_words > 6 && i % key_words == 4 {
                word = substitute(word);
            }
            words[i] = words[i - key_words] ^ word;
        }
        let mut round_keys = [[0; 4]; MOST_ROUNDS + 1];
        for (round_key, words) in round_keys.iter_mut().zip(words.chunks_exact(4)) {
            round_key.copy_from_slice(words);
        }
        Self {
            round_keys,
            rounds: key_words + 6,
        }
    }

    pub(crate) fn encrypt(&self, block: [u8; BLOCK]) -> [u8; BLOCK] {
        let mut state = [0; 4];
        for (column, bytes) in state.iter_mut().zip(block.chunks_exact(4)) {
            *column = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        }
        state = add(state, self.round_keys[0]);
        for round_key in &self.round_keys[1..self.rounds] {
            let columns = shift_rows(state).map(|column| {
                let [a, b, c, d] = column.map(|byte| MIXED[usize::from(byte)]);
                a ^ b.rotate_right(8) ^ c.rotate_right(16) ^ d.rotate_right(24)
            });
            state = add(columns, *round_key);
        }
        let columns = shift_rows(state)
            .map(|column| u32::from_be_bytes(column.map(|byte| SUBSTITUTES[usize::from(byte)])));
        state = add(columns, self.round_keys[self.rounds]);

        let mut encrypted = [0; BLOCK];
        for (bytes, column) in encrypted.chunks_exact_mut(4).zip(state) {
            bytes.copy_from_slice(&column.to_be_bytes());
        }
        encrypted
    }
}

fn substitute(word: u32) -> u32 {
    u32::from_be_bytes(
        word.to_be_bytes()
            .map(|byte| SUBSTITUTES[usize::from(byte)]),
    )
}

fn add(state: [u32; 4], round_key: [u32; 4]) -> [u32; 4] {
    std::array::from_fn(|column| state[column] ^ round_key[column])
}

fn shift_rows(state: [u32; 4]) -> [[u8; 4]; 4] {
    let columns = state.map(u32::to_be_bytes);
    std::array::from_fn(|column| std::array::from_fn(|row| columns[(column + row) % 4][row]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(hex: &str) -> Vec<u8> {
        (0..hex.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn matches_the_vectors_of_nist_sp_800_38a() {
        let plain = [
            "6bc1bee22e409f96e93d7e117393172a",
            "ae2d8a571e03ac9c9eb76fac45af8e51",
            "30c81c46a35ce411e5fbc1191a0a52ef",
        ];
        for (key, encrypted) in [
            (
                "2b7e151628aed2a6abf7158809cf4f3c",
                [
                    "3ad77bb40d7a3660a89ecaf32466ef97",
                    "f5d3d58503b9699de785895a96fdbaaf",
                    "43b1cd7f598ece23881b00e3ed030688",
                ],
            ),
            (
                "8e73b0f7da0e6452c810f32b809079e562f8ead2522c6b7b",
                [
                    "bd334f1d6e45f25ff712a214571fa5cc",
                    "974104846d0ad3ad7734ecb3ecee4eef",
                    "ef7afd2270e2e60adce0ba2face6444e",
                ],
            ),
            (
                "603deb1015ca71be2b73aef0857d77811f352c073b6108d72d9810a30914dff4",
                [
                    "f3eed1bdb5d2a03c064b5a7e3db181f8",
                    "591ccb10d410ed26dc5ba74a31362870",
                    "b6ed21b99ca6f4f9f153e7b1beafed1d",
                ],
            ),
        ] {
            let aes = Aes::new(&bytes(key));
            for (plain, encrypted) in plain.into_iter().zip(encrypted) {
                let block = bytes(plain).try_into().unwrap();
                assert_eq!(aes.encrypt(block)[..], bytes(encrypted), "{key} {plain}");
            }
        }
    }
}
