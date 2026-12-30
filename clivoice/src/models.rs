//! The speech models: where they are kept, and downloading them.

use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};

pub struct Model {
    file: &'static str,
    /// Pinned to a commit, so the content always matches `sha256`.
    url: &'static str,
    size: u64,
    sha256: &'static str,
}

/// Silero voice activity detection, which tells speech from silence.
pub const VAD: Model = Model {
    file: "silero_vad.onnx",
    url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/silero_vad.onnx",
    size: 643_854,
    sha256: "9e2449e1087496d8d4caba907f23e0bd3f78d91fa552479bb9c23ac09cbb1fd6",
};

/// CAM++ from 3D-Speaker, which tells one person's voice from another's.
pub const SPEAKER: Model = Model {
    file: "speaker.onnx",
    url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/speaker-recongition-models/3dspeaker_speech_campplus_sv_zh_en_16k-common_advanced.onnx",
    size: 28_281_165,
    sha256: "53cab20ba8f2eb2f6e2d89ecc18e88ef3222169b61b4419cbc13666744a4574b",
};

/// Qwen3-ASR 0.6B, which understands 30 languages and mixtures of them.
pub mod ears {
    use super::Model;

    macro_rules! file {
        ($name:literal, $size:literal, $sha256:literal) => {
            Model {
                file: concat!("qwen3-asr/", $name),
                url: concat!(
                    "https://huggingface.co/csukuangfj2/sherpa-onnx-qwen3-asr-0.6B-int8-2026-03-25/resolve/68818b2313fe77bd06f6a7c5068ff3ef59d02b8a/",
                    $name
                ),
                size: $size,
                sha256: $sha256,
            }
        };
    }

    pub const FRONTEND: Model = file!(
        "conv_frontend.onnx",
        44_148_281,
        "d22dc4423e0940e49884e903d2ea2f7e5567c14fc1aed97e4e26d6b8f208ef9e"
    );
    pub const ENCODER: Model = file!(
        "encoder.int8.onnx",
        182_491_662,
        "60748d3e6744a57c9c91e1b17424a6c2990567e8adceb0783940c03ed98fa9d9"
    );
    pub const DECODER: Model = file!(
        "decoder.int8.onnx",
        755_914_231,
        "4f6885be5959ae26af3089d38ee7972c5fafbeeb1cf8d5e76eab6d8b61ca5771"
    );
    pub const MERGES: Model = file!(
        "tokenizer/merges.txt",
        1_671_853,
        "8831e4f1a044471340f7c0a83d7bd71306a5b867e95fd870f74d0c5308a904d5"
    );
    pub const TOKENIZER: Model = file!(
        "tokenizer/tokenizer_config.json",
        12_487,
        "4942d005604266809309cabc9f4e9cb89ce855d59b14681fdc0e1cc62ea26c4c"
    );
    pub const VOCABULARY: Model = file!(
        "tokenizer/vocab.json",
        2_776_833,
        "ca10d7e9fb3ed18575dd1e277a2579c16d108e32f27439684afa0e10b1440910"
    );
    pub const ALL: [Model; 6] = [FRONTEND, ENCODER, DECODER, MERGES, TOKENIZER, VOCABULARY];
}

/// Supertonic 3, a natural voice that speaks 31 languages.
pub mod voice {
    use super::Model;

    macro_rules! file {
        ($name:literal, $size:literal, $sha256:literal) => {
            Model {
                file: concat!("supertonic-3/", $name),
                url: concat!(
                    "https://huggingface.co/csukuangfj2/sherpa-onnx-supertonic-3-tts-int8-2026-05-11/resolve/cca5a0e6c96e1d2c720986bf7e75fcc81dee3ae4/",
                    $name
                ),
                size: $size,
                sha256: $sha256,
            }
        };
    }

    pub const DURATION_PREDICTOR: Model = file!(
        "duration_predictor.int8.onnx",
        3_700_147,
        "c3eb91414d5ff8a7a239b7fe9e34e7e2bf8a8140d8375ffb14718b1c639325db"
    );
    pub const TEXT_ENCODER: Model = file!(
        "text_encoder.int8.onnx",
        36_416_150,
        "c7befd5ea8c3119769e8a6c1486c4edc6a3bc8365c67621c881bbb774b9902ff"
    );
    pub const VECTOR_ESTIMATOR: Model = file!(
        "vector_estimator.int8.onnx",
        78_400_833,
        "20cd86fa5c6effedfda0e7cffe5b0569ca401c440a0c3a1d72bf39286c0db3fd"
    );
    pub const VOCODER: Model = file!(
        "vocoder.int8.onnx",
        25_991_073,
        "e923d60f53f95eb1ce235f1dc33ec56d9c057823c96fa6f8acf98f32b0da6152"
    );
    pub const SETTINGS: Model = file!(
        "tts.json",
        8_253,
        "42078d3aef1cd43ab43021f3c54f47d2d75ceb4e75f627f118890128b06a0d09"
    );
    pub const CHARACTERS: Model = file!(
        "unicode_indexer.bin",
        262_144,
        "8402ca48e5189a8950138580b0fff64db6f072f24ac07cd54ba8b2fbb9883b30"
    );
    pub const STYLES: Model = file!(
        "voice.bin",
        517_168,
        "67d5209b0ee8ce6c74105ffbe12fe6a7628aea3b4ba2fcb308a4a67938a93ce8"
    );
}

/// Everything that `clivoice setup` downloads.
const ALL: [Model; 15] = [
    SPEAKER,
    VAD,
    ears::FRONTEND,
    ears::ENCODER,
    ears::DECODER,
    ears::MERGES,
    ears::TOKENIZER,
    ears::VOCABULARY,
    voice::DURATION_PREDICTOR,
    voice::TEXT_ENCODER,
    voice::VECTOR_ESTIMATOR,
    voice::VOCODER,
    voice::SETTINGS,
    voice::CHARACTERS,
    voice::STYLES,
];

pub fn install_all() -> Result<()> {
    ALL.iter().try_for_each(Model::install)
}

pub fn are_installed() -> bool {
    ALL.iter()
        .all(|model| model.is_installed().is_ok_and(|is_installed| is_installed))
}

/// The model libraries only accept paths as text.
pub fn utf8(path: &Path) -> Result<&str> {
    path.to_str()
        .with_context(|| format!("The path {} is not valid Unicode", path.display()))
}

/// The folder named by CLIVOICE_MODELS, or else a `models` folder next to the
/// program, so that a whole installation can live in one place, or else one in
/// the user's own data folder.
pub fn folder() -> Result<PathBuf> {
    if let Some(folder) = std::env::var_os("CLIVOICE_MODELS") {
        return Ok(PathBuf::from(folder));
    }
    let beside = std::env::current_exe()?.with_file_name("models");
    if beside.is_dir() {
        return Ok(beside);
    }
    Ok(home()?.join("models"))
}

/// Where CliVoice lives if the user has not chosen a folder.
pub fn home() -> Result<PathBuf> {
    let dirs = directories::ProjectDirs::from("", "", "clivoice")
        .context("This user account has no home folder to keep CliVoice in")?;
    Ok(dirs.data_local_dir().to_owned())
}

impl Model {
    fn location(&self) -> Result<PathBuf> {
        Ok(folder()?.join(self.file))
    }

    fn is_installed(&self) -> Result<bool> {
        Ok(fs::metadata(self.location()?).is_ok_and(|meta| meta.len() == self.size))
    }

    /// The path of the downloaded model, or an error saying how to download it.
    pub fn path(&self) -> Result<PathBuf> {
        if !self.is_installed()? {
            bail!(
                "The speech model is not downloaded yet. Run `clivoice setup` once (about 1.2 GB)"
            );
        }
        self.location()
    }

    /// Download the model unless it is already here, reporting progress on stderr.
    fn install(&self) -> Result<()> {
        let target = self.location()?;
        if self.is_installed()? {
            eprintln!("{} is already downloaded.", self.file);
            return Ok(());
        }
        fs::create_dir_all(target.parent().unwrap())?;
        // Only a complete, verified file ever gets the final name.
        let partial = target.with_extension("part");
        let result = self.download(&partial);
        if result.is_err() {
            let _ = fs::remove_file(&partial);
        }
        result.with_context(|| format!("{} could not be downloaded", self.file))?;
        fs::rename(&partial, &target)?;
        eprintln!("\r{}: saved to {}", self.file, target.display());
        Ok(())
    }

    fn download(&self, partial: &PathBuf) -> Result<()> {
        let mut response = ureq::get(self.url).call()?;
        let mut body = response.body_mut().as_reader();
        let mut file = File::create(partial)?;
        let mut hash = Sha256::new();
        let mut buffer = vec![0; 1 << 20];
        let (mut done, mut shown) = (0, None);
        loop {
            let count = body.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            hash.update(&buffer[..count]);
            file.write_all(&buffer[..count])?;
            done += count as u64;
            let percent = done * 100 / self.size;
            if shown != Some(percent) {
                eprint!("\r{}: {percent}%", self.file);
                shown = Some(percent);
            }
        }
        file.sync_all()?;
        let actual: String = hash
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        if actual != self.sha256 {
            bail!("the downloaded file is incomplete or was altered (checksum mismatch)");
        }
        Ok(())
    }
}
