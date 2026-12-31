use crate::name::ArchivePath;
use crate::options::DecodeName;

pub(crate) struct NameReader<'a> {
    decode: Option<DecodeName<'a>>,
}

impl<'a> NameReader<'a> {
    pub(crate) fn new(decode: Option<DecodeName<'a>>) -> Self {
        Self { decode }
    }

    pub(crate) fn tar_path(&mut self, stored: Vec<u8>) -> ArchivePath {
        ArchivePath::new(self.tar_name(stored.clone()), stored)
    }

    pub(crate) fn tar_name(&mut self, name: Vec<u8>) -> Vec<u8> {
        self.as_utf8(name).unwrap_or_else(|name| name)
    }

    pub(crate) fn zip_path(
        &mut self,
        stored: &[u8],
        unicode_path: Option<Vec<u8>>,
        is_from_windows: bool,
    ) -> ArchivePath {
        let known = unicode_path.map_or_else(|| self.as_utf8(stored.to_vec()), Ok);
        let text = match known {
            Ok(path) if is_from_windows && !path.contains(&b'/') => with_slashes(path),
            Ok(path) => path,
            Err(stored) => from_code_page_437(&stored).into_bytes(),
        };
        ArchivePath::new(text, stored.to_vec())
    }

    pub(crate) fn zip_name(&mut self, name: Vec<u8>) -> Vec<u8> {
        self.as_utf8(name)
            .unwrap_or_else(|name| from_code_page_437(&name).into_bytes())
    }

    fn as_utf8(&mut self, name: Vec<u8>) -> Result<Vec<u8>, Vec<u8>> {
        if std::str::from_utf8(&name).is_ok() {
            return Ok(name);
        }
        let decoded = self.decode.as_mut().and_then(|decode| decode(&name));
        decoded.map(String::into_bytes).ok_or(name)
    }
}

fn with_slashes(mut path: Vec<u8>) -> Vec<u8> {
    for byte in path.iter_mut().filter(|byte| **byte == b'\\') {
        *byte = b'/';
    }
    path
}

/// The upper half of code page 437, after `CP437.TXT` of the Unicode
/// Consortium. The lower half is ASCII.
const CODE_PAGE_437: &str = "\
    ÇüéâäàåçêëèïîìÄÅ\
    ÉæÆôöòûùÿÖÜ¢£¥₧ƒ\
    áíóúñÑªº¿⌐¬½¼¡«»\
    ░▒▓│┤╡╢╖╕╣║╗╝╜╛┐\
    └┴┬├─┼╞╟╚╔╩╦╠═╬╧\
    ╨╤╥╙╘╒╓╫╪┘┌█▄▌▐▀\
    αßΓπΣσµτΦΘΩδ∞φε∩\
    ≡±≥≤⌠⌡÷≈°∙·√ⁿ²■\u{a0}\
";

fn from_code_page_437(name: &[u8]) -> String {
    let char = |&byte: &u8| match byte.checked_sub(0x80) {
        None => char::from(byte),
        Some(index) => CODE_PAGE_437
            .chars()
            .nth(index.into())
            .expect("the table has 128 characters"),
    };
    name.iter().map(char).collect()
}
