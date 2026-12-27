use arrayvec::ArrayString;
use std::fmt;
use std::fmt::Write;
use std::iter;
use std::ops;
use std::slice;

const SEGMENT_LENGTH: usize = 4;
// CHUNK_LENGTH should be a multiple of SEGMENT_LENGTH
const CHUNK_LENGTH: usize = 16;

const NUM_SEGMENTS_PER_CHUNK: usize = (CHUNK_LENGTH + SEGMENT_LENGTH - 1) / SEGMENT_LENGTH;

// Formatted line prefix before the hexadecimal offset column:
// "|" + hex bytes + segment spaces + "| " + ASCII column + " ".
const PREFIX_LENGTH: usize =
    1 + CHUNK_LENGTH * 2 + (NUM_SEGMENTS_PER_CHUNK - 1) + 2 + CHUNK_LENGTH + 1;
// Allocate enough space for PREFIX_LENGTH plus the full hex width of `usize::MAX`
// (16 digits on 64-bit targets: 55 + 16 = 71 bytes).
const BUFFER_LENGTH: usize = PREFIX_LENGTH + std::mem::size_of::<usize>() * 2;

type BufferImpl = ArrayString<BUFFER_LENGTH>;

/// A single line of hexdump output.
///
/// Can be printed using the `{}` (`std::fmt::Display`) formatter.
#[derive(Clone)]
pub struct Line {
    inner: BufferImpl,
}

impl Line {
    fn new(inner: BufferImpl) -> Line {
        Line { inner: inner }
    }
}

impl fmt::Display for Line {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        (**self).fmt(f)
    }
}

impl fmt::Debug for Line {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        (**self).fmt(f)
    }
}

impl ops::Deref for Line {
    type Target = str;
    fn deref(&self) -> &str {
        &self.inner
    }
}

/// Return type of `hexdump_iter`, `Hexdump::new`, and `Hexdump::with_offset`.
pub struct Hexdump<'a> {
    offset: usize,
    end: usize,
    chunks: iter::Enumerate<slice::Chunks<'a, u8>>,
    summary_done: bool,
}

/// Sanitizes a byte for safe output.
///
/// Any printable ASCII character is returned verbatim (including the space
/// character `' '`), for all other bytes, an ASCII dot `'.'` is returned.
pub fn sanitize_byte(byte: u8) -> char {
    if 0x20 <= byte && byte < 0x7f {
        byte as char
    } else {
        '.'
    }
}

/// Prints a hexdump of the given bytes to stdout.
pub fn hexdump(bytes: &[u8]) {
    for s in hexdump_iter(bytes) {
        println!("{}", s);
    }
}

/// Creates a hexdump iterator that yields the individual lines.
pub fn hexdump_iter(bytes: &[u8]) -> Hexdump<'_> {
    Hexdump::new(bytes)
}

impl<'a> Hexdump<'a> {
    /// Creates a new hexdump iterator starting at offset `0`.
    ///
    /// # Examples
    ///
    /// ```
    /// use hexdump::Hexdump;
    ///
    /// let lines: Vec<String> = Hexdump::new(b"abcd").map(|l| l.to_string()).collect();
    /// assert_eq!(lines[0].as_str(), "|61626364|                            abcd             00000000");
    /// assert_eq!(lines[1].trim(), "00000004");
    /// ```
    pub fn new(bytes: &'a [u8]) -> Hexdump<'a> {
        Hexdump::with_offset(bytes, 0)
    }

    /// Creates a new hexdump iterator whose displayed offsets start at `offset`.
    ///
    /// This is useful when dumping a slice taken from a larger buffer or file.
    /// Each chunk line displays `offset + chunk_index * 16`, and the final
    /// summary line displays `offset + bytes.len()`.
    ///
    /// # Panics
    ///
    /// Panics if `offset + bytes.len()` overflows `usize`.
    ///
    /// # Examples
    ///
    /// ```
    /// use hexdump::Hexdump;
    ///
    /// let lines: Vec<String> = Hexdump::with_offset(b"abcd", 0x100)
    ///     .map(|l| l.to_string())
    ///     .collect();
    /// assert_eq!(lines[0].as_str(), "|61626364|                            abcd             00000100");
    /// assert_eq!(lines[1].trim(), "00000104");
    /// ```
    pub fn with_offset(bytes: &'a [u8], offset: usize) -> Hexdump<'a> {
        let end = offset
            .checked_add(bytes.len())
            .expect("hexdump offset + bytes.len() overflows usize");
        Hexdump {
            offset,
            end,
            chunks: bytes.chunks(CHUNK_LENGTH).enumerate(),
            summary_done: false,
        }
    }
}

fn once<T, F: FnOnce() -> T>(once: &mut bool, f: F) -> Option<T> {
    if !*once {
        *once = true;
        Some(f())
    } else {
        None
    }
}

impl<'a> Iterator for Hexdump<'a> {
    type Item = Line;
    fn next(&mut self) -> Option<Line> {
        let summary_done = &mut self.summary_done;
        let offset = self.offset;
        let end = self.end;
        self.chunks
            .next()
            .map(|chunk| hexdump_chunk(offset, chunk))
            .or_else(|| once(summary_done, || hexdump_summary(end)))
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.len(), Some(self.len()))
    }
}

impl<'a> DoubleEndedIterator for Hexdump<'a> {
    fn next_back(&mut self) -> Option<Line> {
        let chunks = &mut self.chunks;
        let offset = self.offset;
        let end = self.end;
        once(&mut self.summary_done, || hexdump_summary(end))
            .or_else(|| chunks.next_back().map(|chunk| hexdump_chunk(offset, chunk)))
    }
}

impl<'a> ExactSizeIterator for Hexdump<'a> {
    fn len(&self) -> usize {
        self.chunks.len() + if !self.summary_done { 1 } else { 0 }
    }
}

fn hexdump_summary(len: usize) -> Line {
    let mut buf = BufferImpl::new();
    buf.write_str("    ").unwrap();
    for _ in 0..CHUNK_LENGTH {
        buf.write_str("   ").unwrap();
    }
    for _ in 1..NUM_SEGMENTS_PER_CHUNK {
        buf.write_str(" ").unwrap();
    }
    write!(buf, "{:08x}", len).unwrap();

    Line::new(buf)
}

fn hexdump_chunk(base_offset: usize, (i, chunk): (usize, &[u8])) -> Line {
    let offset = base_offset + i * CHUNK_LENGTH;

    let mut buf = BufferImpl::new();
    buf.write_str("|").unwrap();

    let mut first = true;
    let mut num_segments = 0;
    let mut num_bytes = 0;
    for segment in chunk.chunks(SEGMENT_LENGTH) {
        if first {
            first = false;
        } else {
            buf.write_str(" ").unwrap();
        }

        num_bytes = 0;
        for &b in segment {
            write!(buf, "{:02x}", b).unwrap();
            num_bytes += 1;
        }
        num_segments += 1;
    }

    buf.write_str("| ").unwrap();
    for _ in num_bytes..SEGMENT_LENGTH {
        buf.write_str("  ").unwrap();
    }
    for _ in num_segments..NUM_SEGMENTS_PER_CHUNK {
        for _ in 0..SEGMENT_LENGTH {
            buf.write_str("  ").unwrap();
        }
        buf.write_str(" ").unwrap();
    }

    for &b in chunk {
        write!(buf, "{}", sanitize_byte(b)).unwrap();
    }

    for _ in chunk.len()..CHUNK_LENGTH {
        buf.write_str(" ").unwrap();
    }

    buf.write_str(" ").unwrap();
    write!(buf, "{:08x}", offset).unwrap();

    Line::new(buf)
}

#[cfg(test)]
mod test {
    use super::hexdump_iter;
    use super::sanitize_byte;
    use super::Hexdump;
    use super::CHUNK_LENGTH;

    use std::collections::HashSet;
    use std::convert::TryFrom;

    quickcheck! {
        fn length(bytes: Vec<u8>) -> bool {
            let len = hexdump_iter(b"").next().unwrap().len();
            hexdump_iter(&bytes).all(|s| s.len() == len)
        }

        fn ascii_only_no_cc(bytes: Vec<u8>) -> bool {
            hexdump_iter(&bytes).all(|s| s.bytes().all(|b| 0x20 <= b && b < 0x7f))
        }

        fn summary(bytes: Vec<u8>) -> bool {
            usize::from_str_radix(hexdump_iter(&bytes).last().unwrap().trim(), 16).ok()
                == Some(bytes.len())
        }

        fn chars_existent(bytes: Vec<u8>) -> bool {
            let printable_chars: HashSet<_> = bytes.iter()
                .filter(|&&b| 0x20 <= b && b < 0x7f)
                .map(|&b| b as char)
                .collect();
            let lines: Vec<_> = hexdump_iter(&bytes).map(|l| l.to_owned()).collect();
            let printed_chars: HashSet<_> = lines.iter()
                .flat_map(|l| l.chars())
                .collect();

            printable_chars.is_subset(&printed_chars)
        }

        fn line_count(bytes: Vec<u8>) -> bool {
            let expected = (bytes.len() + CHUNK_LENGTH - 1) / CHUNK_LENGTH + 1;
            hexdump_iter(&bytes).len() == expected
                && hexdump_iter(&bytes).count() == expected
        }

        fn with_offset_zero_matches_hexdump_iter(bytes: Vec<u8>) -> bool {
            let expected: Vec<_> = hexdump_iter(&bytes).map(|l| l.to_string()).collect();
            let from_new: Vec<_> = Hexdump::new(&bytes).map(|l| l.to_string()).collect();
            let from_with_offset: Vec<_> = Hexdump::with_offset(&bytes, 0)
                .map(|l| l.to_string())
                .collect();
            from_new == expected && from_with_offset == expected
        }

        fn with_offset_offsets_and_summary(bytes: Vec<u8>, raw_offset: usize) -> bool {
            let offset = raw_offset.min(usize::MAX - bytes.len());
            let lines: Vec<_> = Hexdump::with_offset(&bytes, offset)
                .map(|l| l.to_string())
                .collect();
            let expected_lines = (bytes.len() + CHUNK_LENGTH - 1) / CHUNK_LENGTH + 1;
            if lines.len() != expected_lines {
                return false;
            }
            let ascii_ok = lines
                .iter()
                .all(|s| s.bytes().all(|b| 0x20 <= b && b < 0x7f));
            let chunks_ok = lines[..lines.len() - 1]
                .iter()
                .enumerate()
                .all(|(i, line)| {
                    line.split_whitespace()
                        .last()
                        .and_then(|tok| usize::from_str_radix(tok, 16).ok())
                        == Some(offset + i * CHUNK_LENGTH)
                });
            let summary_ok =
                usize::from_str_radix(lines.last().unwrap().trim(), 16).ok()
                    == Some(offset + bytes.len());
            ascii_ok && chunks_ok && summary_ok
        }

        fn with_offset_rev_matches_forward(bytes: Vec<u8>, raw_offset: usize) -> bool {
            let offset = raw_offset.min(usize::MAX - bytes.len());
            let forward: Vec<_> = Hexdump::with_offset(&bytes, offset)
                .map(|l| l.to_string())
                .collect();
            let mut backward: Vec<_> = Hexdump::with_offset(&bytes, offset)
                .rev()
                .map(|l| l.to_string())
                .collect();
            backward.reverse();
            forward == backward
        }

        fn with_offset_exact_size(bytes: Vec<u8>, raw_offset: usize) -> bool {
            let offset = raw_offset.min(usize::MAX - bytes.len());
            let mut iter = Hexdump::with_offset(&bytes, offset);
            let mut expected = (bytes.len() + CHUNK_LENGTH - 1) / CHUNK_LENGTH + 1;
            loop {
                if iter.len() != expected || iter.size_hint() != (expected, Some(expected)) {
                    return false;
                }
                match iter.next() {
                    Some(_) => expected -= 1,
                    None => return expected == 0,
                }
            }
        }
    }

    #[test]
    fn test_sanitize_byte() {
        for i in 0..256u16 {
            let i = u8::try_from(i).unwrap();
            assert!(sanitize_byte(i) == '.' || sanitize_byte(i) == i as char);
        }
    }

    #[test]
    fn test_with_offset_zero_matches_hexdump_iter() {
        let samples: &[&[u8]] = &[
            b"",
            b"a",
            b"0123456789abcdef",
            b"12345\0\r\n\t .abcdef",
            &[0u8; 33],
        ];
        for sample in samples {
            let expected: Vec<_> = hexdump_iter(sample).map(|l| l.to_string()).collect();
            let from_new: Vec<_> = Hexdump::new(sample).map(|l| l.to_string()).collect();
            let from_with_offset: Vec<_> = Hexdump::with_offset(sample, 0)
                .map(|l| l.to_string())
                .collect();
            assert_eq!(from_new, expected);
            assert_eq!(from_with_offset, expected);
        }
    }

    #[test]
    fn test_with_offset_aligned_and_unaligned() {
        let lines_0x10: Vec<_> = Hexdump::with_offset(b"12345\0\r\n\t .abcdef", 0x10)
            .map(|l| l.to_string())
            .collect();
        assert_eq!(
            lines_0x10,
            vec![
                "|31323334 35000d0a 09202e61 62636465| 12345.... .abcde 00000010",
                "|66|                                  f                00000020",
                "                                                       00000021",
            ]
        );
        assert!(lines_0x10.iter().all(|l| l.len() == 63));

        let lines_0x100: Vec<_> = Hexdump::with_offset(b"0123456789abcdef", 0x100)
            .map(|l| l.to_string())
            .collect();
        assert_eq!(
            lines_0x100,
            vec![
                "|30313233 34353637 38396162 63646566| 0123456789abcdef 00000100",
                "                                                       00000110",
            ]
        );

        let lines_0x1234: Vec<_> = Hexdump::with_offset(b"0123456789abcdefXYZ", 0x1234)
            .map(|l| l.to_string())
            .collect();
        assert_eq!(
            lines_0x1234,
            vec![
                "|30313233 34353637 38396162 63646566| 0123456789abcdef 00001234",
                "|58595a|                              XYZ              00001244",
                "                                                       00001247",
            ]
        );

        let lines_empty: Vec<_> = Hexdump::with_offset(b"", 0x1234)
            .map(|l| l.to_string())
            .collect();
        assert_eq!(
            lines_empty,
            vec!["                                                       00001234"]
        );
    }

    #[test]
    fn test_with_offset_double_ended_and_exact_size() {
        let data = b"0123456789abcdef0123456789abcdefXY";
        let mut iter = Hexdump::with_offset(data, 0x20);
        assert_eq!(iter.len(), 4);
        assert_eq!(iter.size_hint(), (4, Some(4)));

        assert_eq!(
            iter.next().unwrap().to_string(),
            "|30313233 34353637 38396162 63646566| 0123456789abcdef 00000020"
        );
        assert_eq!(iter.len(), 3);
        assert_eq!(iter.size_hint(), (3, Some(3)));

        assert_eq!(
            iter.next_back().unwrap().to_string(),
            "                                                       00000042"
        );
        assert_eq!(iter.len(), 2);
        assert_eq!(iter.size_hint(), (2, Some(2)));

        assert_eq!(
            iter.next_back().unwrap().to_string(),
            "|5859|                                XY               00000040"
        );
        assert_eq!(iter.len(), 1);
        assert_eq!(iter.size_hint(), (1, Some(1)));

        assert_eq!(
            iter.next().unwrap().to_string(),
            "|30313233 34353637 38396162 63646566| 0123456789abcdef 00000030"
        );
        assert_eq!(iter.len(), 0);
        assert_eq!(iter.size_hint(), (0, Some(0)));
        assert!(iter.next().is_none());
        assert!(iter.next_back().is_none());
    }

    #[cfg(target_pointer_width = "64")]
    #[test]
    fn test_with_offset_64bit_large() {
        let lines_9_digits: Vec<_> = Hexdump::with_offset(b"abcd", 0x1_0000_0000)
            .map(|l| l.to_string())
            .collect();
        assert_eq!(
            lines_9_digits,
            vec![
                "|61626364|                            abcd             100000000",
                "                                                       100000004",
            ]
        );

        let crossing_data = [0x41u8; 32];
        let lines_crossing: Vec<_> = Hexdump::with_offset(&crossing_data, 0xffff_fff0)
            .map(|l| l.to_string())
            .collect();
        assert_eq!(lines_crossing.len(), 3);
        assert_eq!(lines_crossing[0].len(), 63);
        assert!(lines_crossing[0].ends_with(" fffffff0"));
        assert_eq!(lines_crossing[1].len(), 64);
        assert!(lines_crossing[1].ends_with(" 100000000"));
        assert_eq!(lines_crossing[2].len(), 64);
        assert_eq!(lines_crossing[2].trim(), "100000010");

        let lines_16_digits: Vec<_> =
            Hexdump::with_offset(b"0123456789abcdef", 0x1234_5678_9abc_def0)
                .map(|l| l.to_string())
                .collect();
        assert_eq!(
            lines_16_digits,
            vec![
                "|30313233 34353637 38396162 63646566| 0123456789abcdef 123456789abcdef0",
                "                                                       123456789abcdf00",
            ]
        );
        assert_eq!(lines_16_digits[0].len(), 71);
        assert_eq!(lines_16_digits[1].len(), 71);

        let lines_max_end: Vec<_> = Hexdump::with_offset(b"0123456789abcdef", usize::MAX - 16)
            .map(|l| l.to_string())
            .collect();
        assert_eq!(
            lines_max_end,
            vec![
                "|30313233 34353637 38396162 63646566| 0123456789abcdef ffffffffffffffef",
                "                                                       ffffffffffffffff",
            ]
        );

        let lines_max_empty: Vec<_> = Hexdump::with_offset(b"", usize::MAX)
            .map(|l| l.to_string())
            .collect();
        assert_eq!(
            lines_max_empty,
            vec!["                                                       ffffffffffffffff"]
        );
    }

    #[test]
    #[should_panic(expected = "overflows usize")]
    fn test_with_offset_overflow_panics() {
        let _ = Hexdump::with_offset(b"a", usize::MAX);
    }

    #[test]
    #[should_panic(expected = "overflows usize")]
    fn test_with_offset_overflow_multibyte_panics() {
        let _ = Hexdump::with_offset(&[0u8; 16], usize::MAX - 15);
    }
}
