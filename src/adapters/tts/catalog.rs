use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub enum ModelId {
    #[default]
    #[serde(rename = "melo-tts-zh-en-int8")]
    Melo,
    #[serde(rename = "kokoro-int8-multi-lang-v1_1")]
    Kokoro,
    #[serde(rename = "kitten-nano-en-v0_2-fp16")]
    Kitten,
}

pub const MODELS: [ModelId; 3] = [ModelId::Melo, ModelId::Kokoro, ModelId::Kitten];

pub struct File {
    pub name: &'static str,
    pub bytes: u64,
    pub sha256: &'static str,
}

pub enum Package {
    Files { base: &'static str, files: &'static [File] },
    Archive { file: File, files: usize, expanded_bytes: u64, tree_sha256: &'static str },
}

#[derive(Clone, Copy, Serialize)]
pub struct Speaker {
    pub id: u16,
    pub name: &'static str,
    pub language: &'static str,
    pub gender: &'static str,
}

pub struct Model {
    pub slug: &'static str,
    pub name: &'static str,
    pub revision: &'static str,
    pub source_url: &'static str,
    pub license: &'static str,
    pub primary: (&'static str, u64),
    pub package: Package,
    pub args: &'static [&'static str],
    pub speakers: &'static [Speaker],
}

impl ModelId {
    pub fn spec(self) -> &'static Model {
        match self {
            Self::Melo => &MELO,
            Self::Kokoro => &KOKORO,
            Self::Kitten => &KITTEN,
        }
    }
}

impl Model {
    pub fn download_bytes(&self) -> u64 {
        match &self.package {
            Package::Files { files, .. } => files.iter().map(|file| file.bytes).sum(),
            Package::Archive { file, .. } => file.bytes,
        }
    }
}

const fn voice(id: u16, name: &'static str, language: &'static str, gender: &'static str) -> Speaker {
    Speaker { id, name, language, gender }
}

const MELO: Model = Model {
    slug: "melo-tts-zh-en-int8",
    name: "MeloTTS",
    revision: "a0d5c6a264c0ef92d70d8661d8cc502d79627cd6",
    source_url: "https://huggingface.co/csukuangfj/vits-melo-tts-zh_en/tree/a0d5c6a264c0ef92d70d8661d8cc502d79627cd6",
    license: "MIT",
    primary: ("model.int8.onnx", 53_517_430),
    package: Package::Files {
        base: "https://huggingface.co/csukuangfj/vits-melo-tts-zh_en/resolve/a0d5c6a264c0ef92d70d8661d8cc502d79627cd6",
        files: &[
            File { name: "model.int8.onnx", bytes: 53_517_430, sha256: "f085f5079e05f039b800aeb542f5253c26a303211b0c6465d0d9387977855a63" },
            File { name: "lexicon.txt", bytes: 6_837_671, sha256: "7236884b02435ac5d10cf69b4be40a61b45aa676b5300f0e412f185748fee528" },
            File { name: "tokens.txt", bytes: 655, sha256: "d18664a7e12bd7ea1022ddaf951e534e136815016c5a809d6b64156bffb4369d" },
            File { name: "date.fst", bytes: 59_154, sha256: "eb8aa079ae3cb81d8f4404992f39d61a0cb990947512b5b8d1e54d1f6980e718" },
            File { name: "phone.fst", bytes: 88_630, sha256: "1ac2b6fa56b1442320c4de7db08353bab8963a2b57f365eebcdd3a2d3562f8d7" },
            File { name: "number.fst", bytes: 64_482, sha256: "743f402181fcfebf76cc2f0546b71fa26476e626fbe4e460fb7b4c3a7a8bd5bd" },
            File { name: "LICENSE", bytes: 1_053, sha256: "88a50e5a02bbc2a5c2f084dc19da751aa97b1690f5fda76cd8005c8634d1ca70" },
        ],
    },
    args: &["--vits-model=model.int8.onnx", "--vits-tokens=tokens.txt", "--vits-lexicon=lexicon.txt",
        "--tts-rule-fsts=date.fst,phone.fst,number.fst"],
    speakers: &[voice(0, "Melo", "zh-en", "female")],
};

const KOKORO: Model = Model {
    slug: "kokoro-int8-multi-lang-v1_1",
    name: "Kokoro 1.1",
    revision: "sha256:259c9c8bc906d6078e4e0570421885dabb68b539c2f970fcbb890a58eeaf3e9c",
    source_url: "https://k2-fsa.github.io/sherpa/onnx/tts/all/Chinese-English/kokoro-multi-lang-v1_1.html",
    license: "Apache-2.0",
    primary: ("model.int8.onnx", 114_203_914),
    package: Package::Archive {
        file: File { name: "kokoro-int8-multi-lang-v1_1.tar.bz2", bytes: 147_052_523,
            sha256: "259c9c8bc906d6078e4e0570421885dabb68b539c2f970fcbb890a58eeaf3e9c" },
        files: 377, expanded_bytes: 215_227_172,
        tree_sha256: "f3d76d51cdb78839855f4bd505b2fa225c0cc1c95fc18473e14540f7153701a5",
    },
    args: &["--kokoro-model=model.int8.onnx", "--kokoro-voices=voices.bin", "--kokoro-tokens=tokens.txt",
        "--kokoro-data-dir=espeak-ng-data"],
    speakers: &[
        voice(3, "zf_001", "zh", "female"), voice(19, "zf_027", "zh", "female"),
        voice(50, "zf_086", "zh", "female"), voice(58, "zm_009", "zh", "male"),
        voice(73, "zm_035", "zh", "male"), voice(101, "zm_098", "zh", "male"),
        voice(0, "Maple", "en-us", "female"), voice(1, "Sol", "en-us", "female"),
        voice(2, "Vale", "en-gb", "female"),
    ],
};

const KITTEN: Model = Model {
    slug: "kitten-nano-en-v0_2-fp16",
    name: "KittenTTS Nano",
    revision: "sha256:0345a8a2f4a710cb8f7912c9a731ded8b3e1e69b33a871efa95c2e64651518fe",
    source_url: "https://k2-fsa.github.io/sherpa/onnx/tts/all/English/kitten-nano-en-v0_2.html",
    license: "Apache-2.0",
    primary: ("model.fp16.onnx", 23_804_897),
    package: Package::Archive {
        file: File { name: "kitten-nano-en-v0_2-fp16.tar.bz2", bytes: 26_586_708,
            sha256: "0345a8a2f4a710cb8f7912c9a731ded8b3e1e69b33a871efa95c2e64651518fe" },
        files: 360, expanded_bytes: 41_817_958,
        tree_sha256: "e27a6803d49bf9e6fde2292d37e41a56f817ef0af9c60c4504db4fa6711066a3",
    },
    args: &["--kitten-model=model.fp16.onnx", "--kitten-voices=voices.bin",
        "--kitten-tokens=tokens.txt", "--kitten-data-dir=espeak-ng-data"],
    speakers: &[
        voice(0, "2M", "en", "male"), voice(1, "2F", "en", "female"),
        voice(2, "3M", "en", "male"), voice(3, "3F", "en", "female"),
        voice(4, "4M", "en", "male"), voice(5, "4F", "en", "female"),
        voice(6, "5M", "en", "male"), voice(7, "5F", "en", "female"),
    ],
};
