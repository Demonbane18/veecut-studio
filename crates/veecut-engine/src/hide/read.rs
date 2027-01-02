//! Reads the text in a picture with what the computer has for it: Vision on a Mac and
//! Windows.Media.Ocr on Windows. Nothing is downloaded and no picture leaves the computer.

use anyhow::Result;

use crate::project::Rect;

/// A word in a picture, and where it is in fractions of it.
pub(super) type Word = (String, Rect);

/// Whether this computer can read text in pictures.
pub(super) fn ready() -> bool {
    cfg!(any(target_os = "macos", windows))
}

/// The lines of text in a grey picture of `w` x `h` pixels, each with its words in order.
#[cfg(target_os = "macos")]
pub(super) fn lines(grey: &[u8], (w, h): (usize, usize)) -> Result<Vec<Vec<Word>>> {
    use objc2::AnyThread;
    use objc2::rc::autoreleasepool;
    use objc2_foundation::{NSArray, NSData, NSDictionary, NSRange};
    use objc2_vision::{
        VNImageRequestHandler, VNRecognizeTextRequest, VNRequest, VNRequestTextRecognitionLevel,
    };

    let failed =
        |e: &dyn std::fmt::Display| anyhow::anyhow!("macOS could not read the picture: {e}");
    autoreleasepool(|_| {
        let request = VNRecognizeTextRequest::new();
        request.setRecognitionLevel(VNRequestTextRecognitionLevel::Accurate);
        // A name is no word of a language.
        request.setUsesLanguageCorrection(false);
        // The newer one is made ready for the graphics chip first, which takes half a minute and
        // can fail. This one starts at once and reads a screen in under 0.1 s.
        #[allow(deprecated)]
        unsafe {
            request.setRevision(2);
            request.setUsesCPUOnly(true);
        }
        let data = NSData::with_bytes(&bitmap(grey, w, h));
        let handler = VNImageRequestHandler::initWithData_options(
            VNImageRequestHandler::alloc(),
            &data,
            &NSDictionary::new(),
        );
        let requests = NSArray::from_slice(&[&*request as &VNRequest]);
        handler
            .performRequests_error(&requests)
            .map_err(|e| failed(&e))?;
        let mut lines = Vec::new();
        for seen in request.results().iter().flatten() {
            let Some(text) = seen.topCandidates(1).firstObject() else {
                continue;
            };
            let said = text.string().to_string();
            let mut words = Vec::new();
            for (from, word) in places(&said) {
                let range = NSRange::new(from, word.encode_utf16().count());
                let place = unsafe {
                    match text.boundingBoxForRange_error(range) {
                        Ok(place) => place.boundingBox(),
                        Err(_) => seen.boundingBox(),
                    }
                };
                // Measured from the bottom up.
                let rect = Rect {
                    x: place.origin.x as f32,
                    y: (1.0 - place.origin.y - place.size.height) as f32,
                    w: place.size.width as f32,
                    h: place.size.height as f32,
                };
                words.push((latin(word), rect));
            }
            lines.push(words);
        }
        Ok(lines)
    })
}

/// "KC M." as Vision now and then reads it, with Cyrillic letters that look the same, in the letters
/// that somebody types. A word with a letter that only Cyrillic has stays as it is.
#[cfg(target_os = "macos")]
fn latin(word: &str) -> String {
    const SAME: [(&str, &str); 2] = [
        (
            "АВЕЅІЈКМНОРСТУХаеѕіјкморстух",
            "ABESIJKMHOPCTYXaesijkmopctyx",
        ),
        ("ΑΒΕΖΗΙΚΜΝΟΡΤΥΧ", "ABEZHIKMNOPTYX"),
    ];
    let one = |c: char| {
        if c.is_ascii() || !c.is_alphabetic() || c < '\u{370}' {
            return Some(c);
        }
        let of = |(from, to): &(&str, &str)| {
            let at = from.chars().position(|other| other == c)?;
            to.chars().nth(at)
        };
        SAME.iter().find_map(of)
    };
    let letters: Option<String> = word.chars().map(one).collect();
    letters.unwrap_or_else(|| word.to_owned())
}

/// The words of a line, with where each begins in UTF-16 units.
#[cfg(target_os = "macos")]
fn places(line: &str) -> Vec<(usize, &str)> {
    let mut at = 0;
    let mut words = Vec::new();
    for piece in line.split_inclusive(char::is_whitespace) {
        let word = piece.trim_end();
        if !word.is_empty() {
            words.push((at, word));
        }
        at += piece.encode_utf16().count();
    }
    words
}

/// A grey picture as a BMP file, which needs no packing.
#[cfg(target_os = "macos")]
fn bitmap(grey: &[u8], w: usize, h: usize) -> Vec<u8> {
    const HEAD: usize = 14 + 40 + 256 * 4;
    let row = w.next_multiple_of(4);
    let size = HEAD + row * h;
    let mut file = Vec::with_capacity(size);
    file.extend(b"BM");
    let mut put = |values: &[u32]| values.iter().for_each(|v| file.extend(v.to_le_bytes()));
    put(&[size as u32, 0, HEAD as u32, 40, w as u32]);
    // A negative height: the first row is the top one.
    put(&[
        (h as u32).wrapping_neg(),
        1 | 8 << 16,
        0,
        0,
        2835,
        2835,
        256,
        0,
    ]);
    put(&std::array::from_fn::<u32, 256, _>(|v| {
        v as u32 * 0x01_0101
    }));
    for line in grey.chunks_exact(w) {
        file.extend(line);
        file.resize(file.len() + row - w, 0);
    }
    file
}

#[cfg(windows)]
pub(super) fn lines(grey: &[u8], (w, h): (usize, usize)) -> Result<Vec<Vec<Word>>> {
    use anyhow::Context;
    use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
    use windows::Media::Ocr::OcrEngine;
    use windows::Storage::Streams::DataWriter;

    let engine = OcrEngine::TryCreateFromUserProfileLanguages().context(
        "Windows has no text recognition for your language. Add it in Settings > Time & language > Language.",
    )?;
    let read = || -> windows::core::Result<Vec<Vec<Word>>> {
        let writer = DataWriter::new()?;
        writer.WriteBytes(grey)?;
        let pixels = writer.DetachBuffer()?;
        let size = (w as i32, h as i32);
        let picture = SoftwareBitmap::CreateCopyFromBuffer(
            &pixels,
            BitmapPixelFormat::Gray8,
            size.0,
            size.1,
        )?;
        let mut lines = Vec::new();
        for line in engine.RecognizeAsync(&picture)?.join()?.Lines()? {
            let mut words = Vec::new();
            for word in line.Words()? {
                let place = word.BoundingRect()?;
                let rect = Rect {
                    x: place.X / w as f32,
                    y: place.Y / h as f32,
                    w: place.Width / w as f32,
                    h: place.Height / h as f32,
                };
                words.push((word.Text()?.to_string(), rect));
            }
            lines.push(words);
        }
        Ok(lines)
    };
    read().context("Windows could not read the picture")
}

#[cfg(not(any(target_os = "macos", windows)))]
pub(super) fn lines(_: &[u8], _: (usize, usize)) -> Result<Vec<Vec<Word>>> {
    anyhow::bail!("VeeCut can read text in a picture on a Mac and on Windows only.")
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    #[test]
    fn letters_that_look_latin_are() {
        assert_eq!(super::latin("К\u{421}"), "KC");
        assert_eq!(super::latin("\u{41c}."), "M.");
        for word in ["Привет", "Señor", "KC", "7.3K", "日本"] {
            assert_eq!(super::latin(word), word);
        }
    }
}
