//! How a clip's voice can sound, as ffmpeg filters that every build has.

use crate::project::VoiceFx;
use crate::render::math::atempo_chain;

/// The filters that play a clip at `speed` with the voice `fx`. What comes out is as long as
/// without the effect, give or take the moment `atempo` keeps to itself, and every word is where
/// it was within a frame. All of them expect 48 kHz.
pub(crate) fn filters(fx: Option<VoiceFx>, speed: f64) -> Vec<String> {
    // A higher voice is the sound played faster and then slowed down again.
    let pitch = match fx {
        Some(VoiceFx::Deep) => 0.8,
        Some(VoiceFx::High) => 1.28,
        _ => 1.0,
    };
    let mut filters = Vec::new();
    if pitch != 1.0 {
        filters.push(format!("asetrate={:.0},aresample=48000", 48_000.0 * pitch));
    }
    filters.extend(
        atempo_chain(speed / pitch)
            .iter()
            .map(|t| format!("atempo={t:.6}")),
    );
    // Each keeps about the loudness of the voice.
    let sound = match fx {
        None | Some(VoiceFx::Deep | VoiceFx::High) => return filters,
        // Every 8 ms the same pulse in place of the voice's own pitch.
        Some(VoiceFx::Robot) => {
            "afftfilt=real='hypot(re,im)':imag=0:win_size=512:overlap=0.25,highpass=f=90,volume=13dB"
        }
        Some(VoiceFx::Phone) => {
            "highpass=f=350,highpass=f=300,lowpass=f=3200,lowpass=f=3400,acompressor=threshold=0.05:ratio=4:attack=5:release=80:makeup=2,volume=4.5dB"
        }
        // A horn driven too hard, and the wall behind it.
        Some(VoiceFx::Megaphone) => {
            "highpass=f=500,highpass=f=500,lowpass=f=4000,equalizer=f=1800:t=q:w=1.2:g=8,volume=12dB,asoftclip=type=tanh,volume=-5dB,aecho=1:0.6:35:0.25"
        }
        Some(VoiceFx::Radio) => {
            "highpass=f=250,lowpass=f=4500,acompressor=threshold=0.05:ratio=6:attack=3:release=120:makeup=2.5,equalizer=f=1200:t=q:w=0.8:g=4,acrusher=bits=8:mode=log:aa=1:mix=0.5,volume=2dB"
        }
        Some(VoiceFx::Echo) => "aecho=1:0.9:280|560:0.4|0.18",
        Some(VoiceFx::Cave) => {
            "aecho=1:0.75:37|61|97|149|211|307|419:0.5|0.45|0.4|0.34|0.28|0.2|0.13"
        }
        Some(VoiceFx::Underwater) => {
            "lowpass=f=600,lowpass=f=900,vibrato=f=3:d=0.25,aecho=1:0.8:45|90:0.35|0.2,volume=4dB"
        }
    };
    filters.push(sound.into());
    filters
}
