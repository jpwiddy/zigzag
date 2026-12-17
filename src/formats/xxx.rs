//! Singer XXX (Singer's home machines: the Superb EM200, the Legacy SE300…).
//! Header and record layout ported from pyembroidery's XxxWriter (MIT
//! License, Copyright (c) 2018 Tatarize).
//!
//! A header of 0x100 bytes, then a record for each command: a stitch in
//! two bytes, a jump, trim or change of thread in four (`7F`, its code and
//! the move), the end mark `7F 7F 02 14`, and the threads' RGB.

use super::{Cmd, ExportOptions, Op, StreamOptions, commands, stream_bounds};
use crate::design::Design;

/// The longest step written, units: every record moves one signed byte per
/// axis. (pyembroidery writes a longer stitch as `7D` and two words, but
/// its reader, like others, takes `7D` for a move: so no step here needs
/// it. 12.1 mm, as DST.)
pub const MAX_STEP: f64 = 121.0;

/// The thread colors an XXX holds: its color table has this many slots.
pub const XXX_COLORS: usize = 21;

/// Where the stitches start: the header's size.
pub const STITCHES_AT: usize = 0x100;

pub fn stream_with(d: &Design, opt: &ExportOptions) -> Vec<Cmd> {
    commands(d, &StreamOptions::new(opt, MAX_STEP))
}

pub fn write_xxx(d: &Design) -> Vec<u8> {
    write_xxx_with(d, &ExportOptions::default())
}

pub fn write_xxx_with(d: &Design, opt: &ExportOptions) -> Vec<u8> {
    xxx_file_from_stream(d, &stream_with(d, opt))
}

pub fn xxx_file_from_stream(d: &Design, cmds: &[Cmd]) -> Vec<u8> {
    let threads: Vec<[u8; 3]> = d.blocks.iter().map(|b| b.color).collect();
    xxx_from_stream(&threads, cmds)
}

/// The records for `cmds`, and how many there are.
fn records(cmds: &[Cmd]) -> (Vec<u8>, u32) {
    let mut out = Vec::with_capacity(cmds.len() * 2 + 16);
    let mut count = 0u32;
    let mut put = |out: &mut Vec<u8>, rec: &[u8]| {
        out.extend_from_slice(rec);
        count += 1;
    };
    // A move in steps no longer than a byte holds (the stream's already
    // are: this only keeps a byte from wrapping if one weren't).
    let steps = |dx: i64, dy: i64| {
        let n = (dx.abs().max(dy.abs()) as f64 / MAX_STEP).ceil().max(1.0) as i64;
        (1..=n).map(move |k| (dx * k / n - dx * (k - 1) / n, dy * k / n - dy * (k - 1) / n))
    };
    let (mut xx, mut yy) = (0i64, 0i64);
    for c in cmds {
        let (x, y) = (c.x.round() as i64, c.y.round() as i64);
        let (dx, dy) = (x - xx, y - yy);
        match c.op {
            Op::End => break,
            Op::Stitch => {
                for (sx, sy) in steps(dx, dy) {
                    put(&mut out, &[sx as i8 as u8, (-sy) as i8 as u8]);
                }
            }
            Op::Jump | Op::Trim | Op::ColorChange => {
                // A trim or change of thread is written where the needle
                // is; any move goes in a jump before it (pyembroidery's
                // reader drops a change of thread's move).
                if c.op == Op::Jump || dx != 0 || dy != 0 {
                    for (sx, sy) in steps(dx, dy) {
                        put(&mut out, &[0x7F, 0x01, sx as i8 as u8, (-sy) as i8 as u8]);
                    }
                }
                match c.op {
                    Op::Trim => put(&mut out, &[0x7F, 0x03, 0, 0]),
                    Op::ColorChange => put(&mut out, &[0x7F, 0x08, 0, 0]),
                    _ => {}
                }
            }
        }
        xx = x;
        yy = y;
    }
    (out, count)
}

/// A header field: a 16-bit count of units, held to what it can say.
fn i16_field(v: f64) -> [u8; 2] {
    (v.round().clamp(i16::MIN as f64, i16::MAX as f64) as i16).to_le_bytes()
}

pub fn xxx_from_stream(threads: &[[u8; 3]], cmds: &[Cmd]) -> Vec<u8> {
    let (body, count) = records(cmds);
    let b = stream_bounds(cmds);
    let last = cmds.last().map(|c| (c.x, c.y)).unwrap_or_default();
    let mut f = Vec::with_capacity(STITCHES_AT + body.len() + 16 + 4 * XXX_COLORS);
    f.resize(0x17, 0);
    f.extend_from_slice(&count.to_le_bytes());
    f.resize(0x27, 0);
    f.extend_from_slice(&(threads.len() as u32).to_le_bytes());
    f.extend_from_slice(&[0, 0]);
    // The extent, where the needle ends, and the origin from the bottom-left
    // (in XXX's Y-up units: `-min_x` and `max_y` from Y-down bounds).
    for v in [
        b.max.x - b.min.x,
        b.max.y - b.min.y,
        last.0,
        -last.1,
        -b.min.x,
        b.max.y,
    ] {
        f.extend_from_slice(&i16_field(v));
    }
    f.resize(0xF2, 0);
    f.extend_from_slice(&0x20u16.to_le_bytes());
    f.resize(0xFC, 0);
    let end = (STITCHES_AT + body.len()) as u32;
    f.extend_from_slice(&end.to_le_bytes());
    debug_assert_eq!(f.len(), STITCHES_AT);
    f.extend_from_slice(&body);
    f.extend_from_slice(&[0x7F, 0x7F, 0x02, 0x14]);
    // The threads: each a zero byte and its RGB, the rest of the table's
    // slots empty, and the table's close.
    f.extend_from_slice(&[0, 0]);
    for t in threads {
        f.extend_from_slice(&[0, t[0], t[1], t[2]]);
    }
    for _ in threads.len()..XXX_COLORS {
        f.extend_from_slice(&[0; 4]);
    }
    f.extend_from_slice(&[0x00, 0xFF, 0xFF, 0xFF, 0x00, 0x01]);
    f
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::design::{Block, Design, Run};
    use crate::geom::P;

    fn design(blocks: &[([u8; 3], &[(f64, f64)])]) -> Design {
        Design {
            name: "t".into(),
            blocks: blocks
                .iter()
                .map(|(color, pts)| Block {
                    color: *color,
                    runs: vec![Run {
                        pts: pts.iter().map(|&(x, y)| P::new(x, y)).collect(),
                        trim_before: true,
                    }],
                })
                .collect(),
            ..Design::default()
        }
    }

    fn u32le(b: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
    }

    fn i16le(b: &[u8], at: usize) -> i16 {
        i16::from_le_bytes([b[at], b[at + 1]])
    }

    /// The records between the header and the end mark, split up as a
    /// reader takes them.
    fn records(f: &[u8]) -> Vec<Vec<u8>> {
        let end = u32le(f, 0xFC) as usize;
        let (mut i, mut out) = (0x100, Vec::new());
        while i < end {
            let n = if f[i] == 0x7F { 4 } else { 2 };
            out.push(f[i..i + n].to_vec());
            i += n;
        }
        out
    }

    #[test]
    fn the_header_says_where_the_stitches_end_and_how_many_threads() {
        let d = design(&[
            (
                [237, 23, 31],
                &[(-200.0, 0.0), (-150.0, 30.0), (-100.0, 0.0)],
            ),
            ([10, 85, 163], &[(0.0, -300.0), (300.0, -300.0)]),
        ]);
        let f = write_xxx(&d);
        assert!(f.len() > 0x100, "a header of 0x100 bytes, then stitches");
        assert!(f[..0x17].iter().all(|&b| b == 0));
        let cmds = stream_with(&d, &ExportOptions::default());
        // Every command but the end, as pyembroidery counts them.
        assert_eq!(u32le(&f, 0x17) as usize, records(&f).len());
        assert!(u32le(&f, 0x17) as usize >= cmds.len() - 1);
        assert_eq!(u32le(&f, 0x27), 2, "two threads");
        // The extent, in units (the locks reach a little past the points).
        let b = super::super::stream_bounds(&cmds);
        let (w, h) = (i16le(&f, 0x2D), i16le(&f, 0x2F));
        assert_eq!(
            (w, h),
            ((b.max.x - b.min.x) as i16, (b.max.y - b.min.y) as i16)
        );
        assert!(w >= 500 && h >= 330);
        assert_eq!(i16le(&f, 0xF2), 0x20);
        let end = u32le(&f, 0xFC) as usize;
        assert_eq!(&f[end..end + 4], &[0x7F, 0x7F, 0x02, 0x14]);
    }

    #[test]
    fn each_threads_rgb_is_in_the_color_table_padded_to_its_slots() {
        let d = design(&[
            ([237, 23, 31], &[(0.0, 0.0), (20.0, 0.0)]),
            ([10, 85, 163], &[(0.0, 20.0), (20.0, 20.0)]),
        ]);
        let f = write_xxx(&d);
        let end = u32le(&f, 0xFC) as usize;
        let table = &f[end + 4..];
        assert_eq!(&table[..2], &[0, 0]);
        assert_eq!(&table[2..6], &[0, 237, 23, 31]);
        assert_eq!(&table[6..10], &[0, 10, 85, 163]);
        let slots = 2 + 4 * XXX_COLORS;
        assert!(
            table[10..slots].iter().all(|&b| b == 0),
            "empty slots are zero"
        );
        assert_eq!(&table[slots..], &[0x00, 0xFF, 0xFF, 0xFF, 0x00, 0x01]);
    }

    #[test]
    fn a_long_stitch_is_split_and_never_escaped() {
        // 40 mm in one stitch: past a byte, so it's split into steps.
        let d = design(&[([0, 0, 0], &[(0.0, 0.0), (400.0, 0.0), (400.0, 250.0)])]);
        let f = write_xxx(&d);
        let recs = records(&f);
        assert!(!recs.is_empty());
        for r in &recs {
            // (pyembroidery writes 0x7D and two words for a long stitch,
            // but reads 0x7D back as a move: not written here.)
            assert_ne!(r[0], 0x7D, "no long-stitch escape: {r:02X?}");
            let (dx, dy) = if r[0] == 0x7F {
                (r[2], r[3])
            } else {
                (r[0], r[1])
            };
            assert!((dx as i8).unsigned_abs() as f64 <= MAX_STEP);
            assert!((dy as i8).unsigned_abs() as f64 <= MAX_STEP);
        }
    }

    #[test]
    fn trims_and_changes_of_thread_are_written_in_place() {
        let d = design(&[
            ([255, 0, 0], &[(0.0, 0.0), (50.0, 0.0)]),
            ([0, 0, 255], &[(-300.0, 200.0), (-250.0, 200.0)]),
        ]);
        let recs = records(&write_xxx(&d));
        let control: Vec<&Vec<u8>> = recs.iter().filter(|r| r[0] == 0x7F).collect();
        assert!(control.iter().any(|r| r[1] == 0x03), "a trim");
        assert!(control.iter().any(|r| r[1] == 0x08), "a change of thread");
        assert!(
            control.iter().any(|r| r[1] == 0x01),
            "a jump to the second piece"
        );
        for r in control.iter().filter(|r| r[1] == 0x03 || r[1] == 0x08) {
            assert_eq!(&r[2..], &[0, 0], "{r:02X?} moves nowhere");
        }
    }

    #[test]
    fn more_threads_than_the_table_holds_are_refused() {
        let mut d = design(&[([1, 2, 3], &[(0.0, 0.0), (5.0, 2.0)])]);
        d.blocks.resize(XXX_COLORS, d.blocks[0].clone());
        assert!(super::super::write_format(&d, "xxx").is_ok());
        d.blocks.push(d.blocks[0].clone());
        let err = super::super::write_format(&d, "XXX")
            .unwrap_err()
            .to_string();
        assert!(err.contains("21"), "{err}");
        assert!(super::super::write_format(&d, "dst").is_ok());
    }
}
