//! 文本编码识别与解码。
//!
//! 顺序：BOM → 无 BOM 的 UTF-16 → 合法 UTF-8（零拷贝）→ chardetng 猜测旧编码（GBK/GB18030、Big5 等）。
//! 解码结果统一为 UTF-8 的 `String`，之后的偏移都以它为准。

use chardetng::{EncodingDetector, Iso2022JpDetection, Utf8Detection};
use encoding_rs::{Encoding, UTF_8, UTF_16BE, UTF_16LE};

/// chardetng 只看文件开头这么多字节，足够判断，又不会在超大文件上耗时。
const SNIFF_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug)]
pub struct Decoded {
    pub text: String,
    /// 显示用的编码名，例如 `UTF-8`、`UTF-8 BOM`、`GBK`。
    pub encoding: String,
    /// 解码时遇到了非法字节（已替换为 U+FFFD）。
    pub had_errors: bool,
}

pub fn decode(bytes: Vec<u8>) -> Decoded {
    if let Some((encoding, bom_len)) = Encoding::for_bom(&bytes) {
        if encoding == UTF_8 {
            let mut bytes = bytes;
            bytes.drain(..bom_len);
            return decode_utf8(bytes, "UTF-8 BOM");
        }
        return decode_with(encoding, &bytes[bom_len..], format!("{} BOM", encoding.name()));
    }
    if let Some(encoding) = sniff_utf16(&bytes) {
        return decode_with(encoding, &bytes, encoding.name().to_string());
    }
    let sample = &bytes[..bytes.len().min(SNIFF_BYTES)];
    // 合法 UTF-8；或只是结尾被截断半个字；或只有极少数坏字节。
    let utf8_ok = match std::str::from_utf8(&bytes) {
        Ok(_) => true,
        Err(e) => e.error_len().is_none() || mostly_utf8(sample),
    };
    if utf8_ok {
        return decode_utf8(bytes, "UTF-8");
    }

    let mut detector = EncodingDetector::new(Iso2022JpDetection::Deny);
    detector.feed(sample, sample.len() == bytes.len());
    let encoding = detector.guess(None, Utf8Detection::Allow);
    if encoding == UTF_8 {
        return decode_utf8(bytes, "UTF-8");
    }
    decode_with(encoding, &bytes, encoding.name().to_string())
}

fn decode_utf8(bytes: Vec<u8>, label: &str) -> Decoded {
    match String::from_utf8(bytes) {
        Ok(text) => Decoded { text, encoding: label.into(), had_errors: false },
        Err(e) => Decoded {
            text: String::from_utf8_lossy(e.as_bytes()).into_owned(),
            encoding: label.into(),
            had_errors: true,
        },
    }
}

fn decode_with(encoding: &'static Encoding, bytes: &[u8], label: String) -> Decoded {
    let (text, had_errors) = encoding.decode_without_bom_handling(bytes);
    Decoded { text: text.into_owned(), encoding: label, had_errors }
}

/// 坏字节不到千分之一，且样本里确实有多字节字符：按 UTF-8 处理，坏字节替换掉。
/// GBK、Big5 等旧编码的中文文本几乎每个字都是非法 UTF-8，不会落到这里。
fn mostly_utf8(sample: &[u8]) -> bool {
    let (mut valid, mut invalid, mut multibyte) = (0usize, 0usize, false);
    for chunk in sample.utf8_chunks() {
        valid += chunk.valid().len();
        multibyte |= chunk.valid().bytes().any(|b| b >= 0x80);
        invalid += chunk.invalid().len();
    }
    multibyte && invalid * 1000 <= valid
}

/// 没有 BOM 的 UTF-16。文本文件本不该有 0 字节，有 0 字节时分别按 LE、BE 试解开头一段，
/// 看落在常用区段（ASCII、中日文、标点、全角）的码元比例。只看 0 字节的奇偶位置不可靠：
/// 全角空格 U+3000、“一” U+4E00 这类常用字的低位字节也是 0。
fn sniff_utf16(bytes: &[u8]) -> Option<&'static Encoding> {
    let sample = &bytes[..bytes.len().min(8192) & !1];
    if sample.len() < 4 || !sample.contains(&0) {
        return None;
    }
    let score = |to_unit: fn([u8; 2]) -> u16| {
        let units = sample.as_chunks::<2>().0.iter().map(|&p| to_unit(p));
        units.clone().filter(|&u| plausible_unit(u)).count() as f64 / units.count() as f64
    };
    let (le, be) = (score(u16::from_le_bytes), score(u16::from_be_bytes));
    if le >= 0.9 && le > be {
        Some(UTF_16LE)
    } else if be >= 0.9 && be > le {
        Some(UTF_16BE)
    } else {
        None
    }
}

fn plausible_unit(u: u16) -> bool {
    matches!(u,
        0x09 | 0x0A | 0x0D | 0x20..=0x7E | 0xA0..=0x24F // ASCII 与拉丁字母
        | 0x2000..=0x27BF // 通用标点、符号
        | 0x2E80..=0x30FF // 中日部首、CJK 标点、假名
        | 0x3400..=0x4DBF | 0x4E00..=0x9FFF // 汉字
        | 0xD800..=0xDFFF // 代理对（扩展区汉字、emoji）
        | 0xFF00..=0xFFEF) // 全角形式
}

#[cfg(test)]
mod tests {
    use super::*;
    use encoding_rs::{BIG5, GBK};

    const SAMPLE: &str = "第一章 初入江湖\n　　林凡缓缓推开了房门，山风呼啸而过。“你终于来了。”\n";

    #[test]
    fn utf8_without_and_with_bom() {
        let d = decode(SAMPLE.as_bytes().to_vec());
        assert_eq!((d.text.as_str(), d.encoding.as_str()), (SAMPLE, "UTF-8"));

        let mut bom = vec![0xEF, 0xBB, 0xBF];
        bom.extend_from_slice(SAMPLE.as_bytes());
        let d = decode(bom);
        assert_eq!((d.text.as_str(), d.encoding.as_str()), (SAMPLE, "UTF-8 BOM"));
    }

    #[test]
    fn gbk_is_detected() {
        let text = SAMPLE.repeat(50);
        let (bytes, _, _) = GBK.encode(&text);
        let d = decode(bytes.into_owned());
        assert_eq!(d.text, text);
        assert!(!d.had_errors);
        assert!(d.encoding == "GBK" || d.encoding == "gb18030", "{}", d.encoding);
    }

    #[test]
    fn big5_is_detected() {
        let text = "第一章 初入江湖\n　　林凡緩緩推開了房門，山風呼嘯而過。「你終於來了。」\n".repeat(50);
        let (bytes, _, _) = BIG5.encode(&text);
        let d = decode(bytes.into_owned());
        assert_eq!(d.encoding, "Big5");
        assert_eq!(d.text, text);
    }

    #[test]
    fn utf16_with_and_without_bom() {
        let text = SAMPLE.repeat(20);
        let le: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let d = decode(le.clone());
        assert_eq!((d.text.as_str(), d.encoding.as_str()), (text.as_str(), "UTF-16LE"));

        let be: Vec<u8> = text.encode_utf16().flat_map(u16::to_be_bytes).collect();
        let d = decode(be);
        assert_eq!((d.text.as_str(), d.encoding.as_str()), (text.as_str(), "UTF-16BE"));

        let mut with_bom = vec![0xFF, 0xFE];
        with_bom.extend(le);
        let d = decode(with_bom);
        assert_eq!((d.text.as_str(), d.encoding.as_str()), (text.as_str(), "UTF-16LE BOM"));
    }

    #[test]
    fn truncated_utf8_is_lossy() {
        let mut bytes = SAMPLE.as_bytes().to_vec();
        bytes.extend_from_slice(&"章".as_bytes()[..2]);
        let d = decode(bytes);
        assert!(d.had_errors);
        assert!(d.text.starts_with(SAMPLE));
    }
}
