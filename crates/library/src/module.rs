//! Downloadable modules (`~/Library/Application Support/<APP>/modules/<id>/`): models for the
//! semantic search. Download from Hugging Face with progress and resume after abort
//! (`curl -C -`) from a **fixed revision** (commit hash) per model; every file has a SHA-256 and
//! a size stored in this source. A deviation discards the download with a clear message.
//! Modules installed earlier keep working as long as their files match the checksums.
//! For tests an existing Hugging Face cache can serve as the source (`GRAINEO_MODULE_SOURCE`):
//! then the files there are verified and linked instead of copied (read-only).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::{json, Value};

/// One file of a module with its expected size and SHA-256.
pub struct ModuleFile {
    pub path: &'static str,
    pub target: &'static str,
    pub size: u64,
    pub sha256: &'static str,
}

const fn f(path: &'static str, target: &'static str, size: u64, sha256: &'static str) -> ModuleFile {
    ModuleFile { path, target, size, sha256 }
}

pub struct Definition {
    pub id: &'static str,
    pub name: &'static str,
    /// Where the files are downloaded from ([`Source`]).
    pub source: Source,
    /// path in the repo, target in the module folder, size, SHA-256
    pub files: &'static [ModuleFile],
    pub license: &'static str,
    pub purpose: &'static str,
    /// File produced locally after the download (e.g. a smaller F16 model); `None`: none.
    pub derived: Option<&'static Derived>,
    /// Facts for the model choice in the settings (`None`: not a search model).
    pub info: Option<&'static ModelInfo>,
    /// Licence class: open (may be offered like any module) or non-commercial only (see [`LicenseClass`]).
    pub class: LicenseClass,
}

/// Where a module's files come from. Each kind forms its download address and its label in one place
/// ([`url_for`], [`source_label`]); the pinned size and SHA-256 per file are the check for every kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// Hugging Face repository at a pinned revision (commit hash): `https://huggingface.co/<repo>/resolve/<revision>/<path>`;
    /// the test cache has the Hugging Face layout (`hub/models--…/snapshots/<revision>/`).
    HuggingFace { repo: &'static str, revision: &'static str },
    /// Fixed release location of a code host (GitHub): `<base>/<tag>/<path>`, e.g.
    /// `https://github.com/<owner>/<repo>/releases/download` and the release tag. Redirects to the host's asset
    /// servers are followed by the download (https only). The test source is a plain folder with the files.
    Release { base: &'static str, tag: &'static str },
}

impl Source {
    /// Identifier of the source place: repository (Hugging Face) or release base URL.
    pub const fn repo(&self) -> &'static str {
        match *self {
            Source::HuggingFace { repo, .. } => repo,
            Source::Release { base, .. } => base,
        }
    }

    /// The pin: revision (commit hash) or release tag.
    pub const fn revision(&self) -> &'static str {
        match *self {
            Source::HuggingFace { revision, .. } => revision,
            Source::Release { tag, .. } => tag,
        }
    }
}

impl Definition {
    pub const fn repo(&self) -> &'static str {
        self.source.repo()
    }

    pub const fn revision(&self) -> &'static str {
        self.source.revision()
    }
}

/// Licence class of a module's files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LicenseClass {
    /// Open licence (Apache-2.0, MIT, BSD …) without a restriction of the use.
    Open,
    /// Licence that allows non-commercial use only (e.g. CC BY-NC 4.0). Such a module is optional: graineo never
    /// hosts or ships its files, it is only downloaded from its original source at the user's explicit wish, after
    /// the user confirmed non-commercial use ([`confirm_non_commercial`]); every function that can use it also works
    /// with an open module.
    NonCommercial(&'static NonCommercial),
}

/// Terms of a non-commercial module, shown in the settings and in the confirmation (texts German, translated where
/// displayed).
#[derive(Debug, PartialEq, Eq)]
pub struct NonCommercial {
    /// licence name, e.g. "CC BY-NC 4.0"
    pub name: &'static str,
    /// link to the licence text
    pub url: &'static str,
    /// the core of the licence in one sentence (German)
    pub summary: &'static str,
    /// original source of the model (authors' repository or model card)
    pub source: &'static str,
    /// attribution as the licence asks for (authors, title, source)
    pub attribution: &'static str,
}

/// What a search model is and does, for a choice understandable without background knowledge.
/// Texts are German (translated where displayed, `crate::tr` in the app). Numbers are measured on this
/// Mac (M-series, Accelerate) with graineo's own implementation unless the source says otherwise.
pub struct ModelInfo {
    /// short display name
    pub title: &'static str,
    /// purpose in one sentence
    pub summary: &'static str,
    /// `"text"` (search words → vector) or `"image"` (photo → vector)
    pub kind: &'static str,
    pub languages: &'static str,
    /// manufacturer / authors
    pub maker: &'static str,
    /// licence as on the model card / project
    pub license: &'static str,
    /// bytes on disk once installed (= `Definition::installed_size`)
    pub disk_bytes: u64,
    /// working memory while loaded, MB (measured)
    pub memory_mb: u32,
    /// computing time per search query (text) or per photo (image), ms (measured)
    pub ms_per_item: u32,
    /// loading time, ms (measured, warm file cache)
    pub load_ms: u32,
    /// quality figure, e.g. "R@1 51,9 % (XTD10, Deutsch)"
    pub quality: &'static str,
    /// where the quality figure comes from
    pub quality_source: &'static str,
    /// choosing it means computing all photo vectors again
    pub needs_reindex: bool,
}

/// A file computed from a downloaded one at installation. The source file is removed afterwards and
/// is no longer needed for the status; the result has a pinned size and SHA-256 like a download.
pub struct Derived {
    /// target of the source file in the module folder (consumed)
    pub from: &'static str,
    pub target: &'static str,
    pub size: u64,
    pub sha256: &'static str,
    pub make: fn(&Path, &Path) -> Result<(), String>,
}

impl Definition {
    /// Files that make up the installed module: downloads (without a consumed source) and the derived file.
    fn kept(&self) -> impl Iterator<Item = (&'static str, u64, &'static str)> + '_ {
        let from = self.derived.map(|x| x.from);
        self.files.iter().filter(move |f| Some(f.target) != from).map(|f| (f.target, f.size, f.sha256)).chain(self.derived.map(|x| (x.target, x.size, x.sha256)))
    }

    /// Bytes on disk once installed.
    pub fn installed_size(&self) -> u64 {
        self.kept().map(|k| k.1).sum()
    }
}

pub const TEXT: Definition = Definition {
    id: "text-encoder",
    name: "Text-Encoder (semantische Suche)",
    source: Source::HuggingFace { repo: "sentence-transformers/clip-ViT-B-32-multilingual-v1", revision: "58edf8cada9e398793dca955574a48cbb7f18be2" },
    files: &[
        f("model.safetensors", "model.safetensors", 538947416, "7b968c09938603158413ea2c91af82e82158ebb6db901a6cf97c28ce7d7ebc6d"),
        f("vocab.txt", "vocab.txt", 995526, "fe0fda7c425b48c516fc8f160d594c8022a0808447475c1a7c6d6479763f310c"),
        f("config.json", "config.json", 572, "edc12f518bfc445dedfe8a7c58374ea659525e0b6e67814686bd6cd57f90f8b3"),
        f("2_Dense/model.safetensors", "2_Dense/model.safetensors", 1572984, "d12568dc7300970a4d3dbb49068ad16cd89b99840b74b026f8e48071e9414f74"),
        f("2_Dense/config.json", "2_Dense/config.json", 115, "48f4dfaf605a6c2869cd200970e54911c6c15053781d2bdcf3e81e89e77662ed"),
        f("1_Pooling/config.json", "1_Pooling/config.json", 190, "a37f83ada23e7887be6b88f4998927dbeac0038af301553c7cd5461413bf1a56"),
        f("modules.json", "modules.json", 341, "f83ea5d68ac85ec15f650b350f0dc37b03d63abd60442f518e14c06f479beee6"),
        f("README.md", "README.md", 5647, "023953714bc8541390994257494d21484994d84e45e01cd96304f0b5f9e770a2"),
    ],
    license: "Apache-2.0 (model card sentence-transformers/clip-ViT-B-32-multilingual-v1)",
    purpose: "Suchtext → Vektor im CLIP-Raum, 50+ Sprachen",
    derived: None,
    info: Some(&ModelInfo {
        title: "Standard",
        summary: "Kleines, schnelles Text-Modell: macht aus Suchwörtern einen Vektor, der zu den Bildvektoren passt.",
        kind: "text",
        languages: "50+ Sprachen (u. a. Deutsch, Englisch, Französisch, Spanisch, Japanisch)",
        maker: "sentence-transformers (N. Reimers), destilliert aus OpenAI CLIP",
        license: "Apache-2.0",
        disk_bytes: 538_947_416 + 995_526 + 572 + 1_572_984 + 115 + 190 + 341 + 5647,
        memory_mb: STD_MEMORY_MB,
        ms_per_item: STD_MS,
        load_ms: STD_LOAD_MS,
        quality: STD_QUALITY,
        quality_source: "XTD10 (1000 COCO-Bilder, deutsche Beschriftungen), Text→Bild, eigene Messung mit graineos Nachbau",
        needs_reindex: false,
    }),
    class: LicenseClass::Open,
};

pub const IMAGE: Definition = Definition {
    id: "image-encoder",
    name: "Bild-Encoder (Vektoren für neue Fotos)",
    source: Source::HuggingFace { repo: "sentence-transformers/clip-ViT-B-32", revision: "327ab6726d33c0e22f920c83f2ff9e4bd38ca37f" },
    files: &[
        f("0_CLIPModel/model.safetensors", "model.safetensors", 605157884, "99d28a652e6ec46629ab7047a0ac82c69b1fe11e0ce672c43af65d3a9a3fc05d"),
        f("0_CLIPModel/config.json", "config.json", 4025, "f77ab2f54a03090c5dcac397670c254c39cd7a311611cafb5a79de3b07cd13ff"),
        f("0_CLIPModel/preprocessor_config.json", "preprocessor_config.json", 316, "910e70b3956ac9879ebc90b22fb3bc8a75b6a0677814500101a4c072bd7857bd"),
        f("README.md", "README.md", 1911, "84dc32f9617815fef11181bd6dca41031b7832b7201706fcae6d1776e46a7756"),
    ],
    license: "MIT (OpenAI CLIP), model card sentence-transformers/clip-ViT-B-32",
    purpose: "Foto → Vektor; für Fotos, die noch nicht beschrieben sind",
    derived: None,
    info: None,
    class: LicenseClass::Open,
};

/// CLIP ViT-L/14 image part plus the improved-aesthetic MLP: the image vector of the aesthetic scorer
/// "improved-aesthetic" (and of the personal scorer on L/14). The full CLIP file (text and image part, 1.7 GB) comes
/// from Hugging Face at a pinned revision; at installation only the image part is kept ([`CLIP_L14_IMAGE`], bytes
/// unchanged). The MLP (`sac+logos+ava1-l14-linearMSE.pth`, Apache-2.0) comes with the module from the authors'
/// repository at a pinned commit (one module instead of a dependency between two).
pub const CLIP_L14: Definition = Definition {
    id: "clip-l14",
    name: "Ästhetik (CLIP ViT-L/14 + improved-aesthetic)",
    source: Source::HuggingFace { repo: "openai/clip-vit-large-patch14", revision: "32bd64288804d66eefd0ccbe215aa642df71cc41" },
    files: &[
        f("model.safetensors", "model.safetensors", 1710540580, "a2bf730a0c7debf160f7a6b50b3aaf3703e7e88ac73de7a314903141db026dcb"),
        f("config.json", "config.json", 4519, "8a09b467700c58138c29d53c605b34ebc69beaadd13274a8a2af8ad2c2f4032a"),
        f("preprocessor_config.json", "preprocessor_config.json", 316, "910e70b3956ac9879ebc90b22fb3bc8a75b6a0677814500101a4c072bd7857bd"),
        f("README.md", "README.md", 7947, "de4274ec48590ab3aa1c239720ff55e99a37f4165c117ba3ad7af2b7df72687c"),
        f(
            "https://raw.githubusercontent.com/christophschuhmann/improved-aesthetic-predictor/6934dd81792f086e613a121dbce43082cb8be85e/sac%2Blogos%2Bava1-l14-linearMSE.pth",
            crate::aesthetic::improved::MLP_FILE,
            3714759,
            "21dd590f3ccdc646f0d53120778b296013b096a035a2718c9cb0d511bff0f1e0",
        ),
        f(
            "https://raw.githubusercontent.com/christophschuhmann/improved-aesthetic-predictor/6934dd81792f086e613a121dbce43082cb8be85e/LICENSE",
            "LICENSE-improved-aesthetic-predictor.txt",
            11357,
            "c71d239df91726fc519c6eb72d318ec65820627232b2f796219e87dcf35d0ab4",
        ),
    ],
    license: "MIT/Apache-2.0 (CLIP: MIT, OpenAI, model card openai/clip-vit-large-patch14; improved-aesthetic-predictor: Apache-2.0, code and weights by C. Schuhmann, github.com/christophschuhmann/improved-aesthetic-predictor, trained on SAC, LAION-Logos and AVA ratings)",
    purpose: "Ästhetik: bewertet Fotos nach allgemeinem Geschmack (improved-aesthetic)",
    derived: Some(&Derived { from: "model.safetensors", target: CLIP_L14_IMAGE, size: CLIP_L14_IMAGE_SIZE, sha256: CLIP_L14_IMAGE_SHA, make: extract_clip_image }),
    info: None,
    class: LicenseClass::Open,
};

/// Image part of CLIP ViT-L/14 in the module folder.
pub const CLIP_L14_IMAGE: &str = "image.safetensors";
pub const CLIP_L14_IMAGE_SIZE: u64 = 1_215_914_856;
pub const CLIP_L14_IMAGE_SHA: &str = "9f4718da43c0110374953e381cc40347b7203c1700a09c649f42b5e030ab9429";

/// Keeps only the image part of a full CLIP file (tensor bytes unchanged).
fn extract_clip_image(src: &Path, out: &Path) -> Result<(), String> {
    crate::semantic::safetensors_subset(src, out, &crate::semantic::is_image_tensor)
}

/// SigLIP 2 Base (stage "Ausgewogen" of the search, `search_model.rs`): image and text tower in one file.
pub const SIGLIP_BASE: Definition = Definition {
    id: "siglip2-base",
    name: "Suchmodell Ausgewogen (SigLIP 2 Base)",
    source: Source::HuggingFace { repo: "google/siglip2-base-patch16-256", revision: "3f9f96cb90da5dbc758b01813f2f6f1aee24c1ab" },
    files: &[
        f("model.safetensors", "model.safetensors", 1500985224, "6125cacc01fa93bdc98a0c5101cefcd69b2ed1f8ab4f38d86f4ad5984f5dc863"),
        f("tokenizer.model", "tokenizer.model", 4241003, "61a7b147390c64585d6c3543dd6fc636906c9af3865a5548f27f31aee1d4c8e2"),
        f("config.json", "config.json", 276, "7b5aedcb8893e31376e129c1ffd7a5392f1a806dbc793ce53eda220c2ec59edf"),
        f("preprocessor_config.json", "preprocessor_config.json", 394, "d14ba2ee3fd816f3de8abaddc31953565128eaf37c73ad4bed32101a98465aff"),
        f("README.md", "README.md", 3375, "3f093559c3a18d94d9336249cf2e4e42ec8752413f07eb6634e2820e4ea120ad"),
    ],
    license: "Apache-2.0 (model card google/siglip2-base-patch16-256)",
    purpose: "Foto und Suchtext → Vektor, 109 Sprachen",
    derived: None,
    info: Some(&ModelInfo {
        title: "SigLIP 2 Base",
        summary: "Bild- und Text-Modell in einem: versteht Suchwörter in vielen Sprachen am besten; alle Fotos werden einmal neu eingelesen.",
        kind: "image+text",
        languages: "109 Sprachen im Training",
        maker: "Google",
        license: "Apache-2.0",
        disk_bytes: 1500985224 + 4241003 + 276 + 394 + 3375,
        memory_mb: crate::search_model::MEASURED_BALANCED.0,
        ms_per_item: crate::search_model::MEASURED_BALANCED.2,
        load_ms: 760,
        quality: "Top-1 62,1 %, Top-10 92,1 % (Deutsch)",
        quality_source: "XTD10 (1000 COCO-Bilder, deutsche Beschriftungen), Text→Bild, eigene Messung mit graineos Nachbau",
        needs_reindex: true,
    }),
    class: LicenseClass::Open,
};

/// SigLIP 2 Large (stage "Beste Treffer").
pub const SIGLIP_LARGE: Definition = Definition {
    id: "siglip2-large",
    name: "Suchmodell Beste Treffer (SigLIP 2 Large)",
    source: Source::HuggingFace { repo: "google/siglip2-large-patch16-256", revision: "787800c8990e6f058423089178e718139608408c" },
    files: &[
        f("model.safetensors", "model.safetensors", 3526204360, "fa34f822f016dbb167d8d0e3a8af99b5e199aa28573360d4295252b9ec418e2a"),
        f("tokenizer.model", "tokenizer.model", 4241003, "61a7b147390c64585d6c3543dd6fc636906c9af3865a5548f27f31aee1d4c8e2"),
        f("config.json", "config.json", 537, "172e39dbf0143b8fe22d2f08921730eb8c397967e58cb37d133161e28aa34104"),
        f("preprocessor_config.json", "preprocessor_config.json", 394, "d14ba2ee3fd816f3de8abaddc31953565128eaf37c73ad4bed32101a98465aff"),
        f("README.md", "README.md", 3378, "005588b9d15ae2fcf79107a0d1a83b675541a855c2b4fef6f03ece89d485905e"),
    ],
    license: "Apache-2.0 (model card google/siglip2-large-patch16-256)",
    purpose: "Foto und Suchtext → Vektor, 109 Sprachen, genauer",
    derived: None,
    info: Some(&ModelInfo {
        title: "SigLIP 2 Large",
        summary: "Größere Fassung von SigLIP 2: genauer, aber dreimal so groß und deutlich langsamer beim Einlesen.",
        kind: "image+text",
        languages: "109 Sprachen im Training",
        maker: "Google",
        license: "Apache-2.0",
        disk_bytes: 3526204360 + 4241003 + 537 + 394 + 3378,
        memory_mb: crate::search_model::MEASURED_BEST.0,
        ms_per_item: crate::search_model::MEASURED_BEST.2,
        load_ms: 1600,
        quality: crate::search_model::LARGE_QUALITY,
        quality_source: "XTD10 (1000 COCO-Bilder, deutsche Beschriftungen), Text→Bild, eigene Messung mit graineos Nachbau",
        needs_reindex: true,
    }),
    class: LicenseClass::Open,
};

/// Larger multilingual text model (M-CLIP, XLM-RoBERTa large) for the same image vectors. The F32
/// weights (2.2 GB) are converted to F16 (1.1 GB) after the checked download.
pub const MCLIP: Definition = Definition {
    id: "text-encoder-mclip",
    name: "Text-Modell mehrsprachig groß (M-CLIP)",
    // safetensors variant of the model (equivalent to pytorch_model.bin of the main branch)
    source: Source::HuggingFace { repo: "M-CLIP/XLM-Roberta-Large-Vit-B-32", revision: "5a819f3d77e25bbbf9513a6d335117a6d64fdc16" },
    files: &[
        f("model.safetensors", "model.safetensors", 2241715472, "549b7f6523a32e309a38b6cd2d9a60ffd9ea1a164237a5dc61e25b0f27bc5951"),
        f("tokenizer.json", "tokenizer.json", 9081351, "2a0d7366dd7780ea36cc42431dd74cd79289b783ab01acd33013fcc96865a8e9"),
        f("tokenizer_config.json", "tokenizer_config.json", 399, "dfbf28b57f58ceb96d5a2e384b00c8768a902742e5cacd90f769e350ada9afb1"),
        f("special_tokens_map.json", "special_tokens_map.json", 239, "378eb3bf733eb16e65792d7e3fda5b8a4631387ca04d2015199c4d4f22ae554d"),
        f("config.json", "config.json", 221, "a1f66c67922b5edd63db2ea021acef4121e54aafe38fc829438f0f21cd994921"),
        f("README.md", "README.md", 3813, "96bc6cb5b61855e15b7d34591245c10a03242554b497300b874ba94d86689aef"),
    ],
    license: "MIT (Multilingual-CLIP, F. Carlsson; XLM-RoBERTa MIT)",
    purpose: "Suchtext → Vektor im CLIP-Raum, viele Sprachen, deutlich genauer",
    derived: Some(&Derived {
        from: "model.safetensors",
        target: crate::xlmr::MODEL_F16,
        size: MCLIP_F16_SIZE,
        sha256: MCLIP_F16_SHA,
        make: crate::xlmr::convert_f16,
    }),
    info: Some(&ModelInfo {
        title: "Mehrsprachig groß (M-CLIP)",
        summary: "Großes mehrsprachiges Text-Modell: versteht Suchwörter in vielen Sprachen deutlich besser; die Bildvektoren bleiben.",
        kind: "text",
        languages: "48 Trainingssprachen und weitere über XLM-RoBERTa (100 Sprachen)",
        maker: "F. Carlsson et al. (RISE, Multilingual-CLIP) auf Basis von XLM-RoBERTa large (Facebook AI)",
        license: "MIT",
        disk_bytes: MCLIP_F16_SIZE + 9_081_351 + 399 + 239 + 221 + 3813,
        memory_mb: MCLIP_MEMORY_MB,
        ms_per_item: MCLIP_MS,
        load_ms: MCLIP_LOAD_MS,
        quality: MCLIP_QUALITY,
        quality_source: "XTD10 (1000 COCO-Bilder, deutsche Beschriftungen), Text→Bild, eigene Messung mit graineos Nachbau",
        needs_reindex: false,
    }),
    class: LicenseClass::Open,
};

// Measured 12.11.2026 on an M-series Mac with 16 GB (other builds running, so the times are rather
// on the high side; minimum of the query times: standard 14 ms, M-CLIP 77 ms). Quality: own Rust
// implementation on XTD10 (1000 COCO images), German captions, text→image.
pub const STD_MEMORY_MB: u32 = 550;
pub const STD_MS: u32 = 20;
pub const STD_LOAD_MS: u32 = 1700;
pub const STD_QUALITY: &str = "Top-1 39,2 %, Top-10 79,0 % (Deutsch)";
pub const MCLIP_MEMORY_MB: u32 = 640;
pub const MCLIP_MS: u32 = 130;
pub const MCLIP_LOAD_MS: u32 = 720;
pub const MCLIP_QUALITY: &str = "Top-1 51,9 %, Top-10 88,9 % (Deutsch)";

const MCLIP_F16_SIZE: u64 = 1_121_528_120;
const MCLIP_F16_SHA: &str = "c0056b3e571dd06ac232d884ea25b0eaa6692a98571f6012adb45b0e6417f925";

/// Click selection for masks (MobileSAM: TinyViT image encoder + SAM mask decoder), run with tract on every system.
pub const MOBILESAM: Definition = Definition {
    id: "mobilesam",
    name: "Klick-Auswahl (MobileSAM)",
    source: Source::HuggingFace { repo: "Acly/MobileSAM", revision: "0d3b403339b4674a82493d5e97964dd78089ddc8" },
    files: &[
        f("mobile_sam_image_encoder.onnx", "mobile_sam_image_encoder.onnx", 28157093, "580f5fb648ea1062c0aabc26217aed56921985f03f0cbbd852bba81d760cc749"),
        f("sam_mask_decoder_multi.onnx", "sam_mask_decoder_multi.onnx", 16496559, "8976b90a87ba50a6a72217a5ff994f7d25ce16f2229fcc1ed259e1294c622ffe"),
    ],
    license: "Apache-2.0 (code, ChaoningZhang/MobileSAM), MIT (weights, model card Acly/MobileSAM)",
    purpose: "Masken: Objekt anklicken, Auswahl wird berechnet",
    derived: None,
    info: None,
    class: LicenseClass::Open,
};

/// Sky mask: EoMT-S (T. Kerssies et al., CVPR 2025; panoptic segmentation, COCO, 640 px) with the gate rule of
/// `segment::sky`. The ONNX file is graineo's own export (22.12.2026) of the published weights of
/// `tue-mps/coco_panoptic_eomt_small_640_2x` (revision 10f5326794a8ce7e0e975791033ae1c13aec3767, MIT, model card
/// and the authors' LICENSE checked at the source): PyTorch 2.16 / transformers 5.27, legacy exporter, opset 17,
/// input fixed at 640 × 640, nothing retrained or changed (tool: `re/werkzeuge/himmel-eomt-export/`); the DINOv2-S
/// backbone is Apache-2.0. Run with tract.
/// is published as a release of the `graineo/modules` repository (tag `sky-eomt-s-1`: the ONNX file and the licence
/// text of the authors); the download check (size and SHA-256 below) holds for the files as they are.
pub const SKY: Definition = Definition {
    id: "sky",
    name: "Himmel (EoMT-S)",
    source: Source::Release { base: "https://github.com/graineo/modules/releases/download", tag: "sky-eomt-s-1" },
    files: &[
        f("eomt-s-coco-640.onnx", "eomt-s-coco-640.onnx", 96030105, "c72aac6ed7f92ee03e053fbd18dd5c04428ae070913add62fd92cd753479f0e3"),
        f("LICENSE", "LICENSE", 1094, "0299d15a2f1a7f03c2577fecb7bac793ac558a29e89bec9f6bddf29c850a2812"),
    ],
    license: "MIT (EoMT, Mobile Perception Systems Lab at TU/e: tue-mps/coco_panoptic_eomt_small_640_2x; own ONNX export of the published weights), Apache-2.0 (DINOv2 backbone)",
    purpose: "Masken: Himmel finden",
    derived: None,
    info: None,
    class: LicenseClass::Open,
};

/// Removing objects in the retouch (Big-LaMa inpainting, fixed 512 × 512 input), run with tract on every system.
pub const LAMA: Definition = Definition {
    id: "lama",
    name: "Objekte entfernen (LaMa)",
    source: Source::HuggingFace { repo: "Carve/LaMa-ONNX", revision: "c3c0c9e468934d62e79c329e35d82dd09ff8c444" },
    files: &[f("lama_fp32.onnx", "lama_fp32.onnx", 208044816, "1faef5301d78db7dda502fe59966957ec4b79dd64e16f03ed96913c7a4eb68d6")],
    license: "Apache-2.0 (code advimman/lama, model card Carve/LaMa-ONNX); trained on Places2",
    purpose: "Retusche: markierte Bereiche mit erfundenem Inhalt füllen",
    derived: None,
    info: None,
    class: LicenseClass::Open,
};

/// Depth masks: relative depth with Depth Anything V2 Small (ViT-S, 24.8 M parameters), run with tract on every
/// system. Code and Small weights Apache-2.0 (authors' repository and model card); the ONNX export is the one of
/// onnx-community (model card: Apache-2.0, base model depth-anything/Depth-Anything-V2-Small).
pub const DEPTH: Definition = Definition {
    id: "depth",
    name: "Tiefe (Depth Anything V2 Small)",
    source: Source::HuggingFace { repo: "onnx-community/depth-anything-v2-small", revision: "4472b7362082ad9968fee890ca0f1e5aca36b93d" },
    files: &[
        f("onnx/model.onnx", "model.onnx", 99060839, "afb6a5c28f3b6bf1618c6e43f02073ef9dfdc70e937502d51603e57b0a1df10c"),
        f("README.md", "README.md", 1578, "2fdd0db4eb5d7725fe0f1522e03a63f0b3c7dc93c805669f3322f665fb3b4c86"),
    ],
    license: "Apache-2.0 (code and Small weights: DepthAnything/Depth-Anything-V2, model cards depth-anything/Depth-Anything-V2-Small and onnx-community/depth-anything-v2-small)",
    purpose: "Masken: Entfernung vom Objektiv schätzen (nah ↔ fern)",
    derived: None,
    info: None,
    class: LicenseClass::Open,
};

/// Terms of the larger Depth Anything V2 models (Base, Large): CC BY-NC 4.0 on the authors' model cards and in their
/// repository ("Depth-Anything-V2-Base/Large/Giant models are under the CC-BY-NC-4.0 license").
pub const DEPTH_NC_TERMS: NonCommercial = NonCommercial {
    name: "CC BY-NC 4.0",
    url: "https://creativecommons.org/licenses/by-nc/4.0/legalcode",
    summary: "Das Modell darf mit Namensnennung genutzt und weitergegeben werden, aber nicht für kommerzielle Zwecke.",
    source: "https://github.com/DepthAnything/Depth-Anything-V2",
    attribution: "Depth Anything V2 (L. Yang, B. Kang, Z. Huang, Z. Zhao, X. Xu, J. Feng, H. Zhao), https://github.com/DepthAnything/Depth-Anything-V2, CC BY-NC 4.0; ONNX export onnx-community",
};

/// Optional, better depth (Depth Anything V2 Base, ViT-B, 97.5 M parameters): non-commercial use only.
pub const DEPTH_BASE: Definition = Definition {
    id: "depth-base",
    name: "Tiefe genauer (Depth Anything V2 Base)",
    source: Source::HuggingFace { repo: "onnx-community/depth-anything-v2-base", revision: "dd4557d492cd7b563738ac8d9ccff9094620983c" },
    files: &[
        f("onnx/model.onnx", "model.onnx", 388917010, "dab40f67d5ead5e0ed52acfae41a717a708b02bc57f6cb761c5de828f26a7289"),
        f("README.md", "README.md", 1575, "526657685ec35278fd7dd4ece1008bbd7ae6a6869928648782032802fdcea8e0"),
    ],
    license: "CC BY-NC 4.0 (weights: model card depth-anything/Depth-Anything-V2-Base and DepthAnything/Depth-Anything-V2; ONNX export onnx-community/depth-anything-v2-base)",
    purpose: "Masken: Entfernung genauer schätzen (nur nicht-kommerziell)",
    derived: None,
    info: None,
    class: LicenseClass::NonCommercial(&DEPTH_NC_TERMS),
};

/// Terms of the TOPIQ weights: CC BY-NC-SA 4.0 on the authors' weight repository (`cardData.license` of
/// `chaofengc/IQA-PyTorch-Weights`).
pub const TOPIQ_NC_TERMS: NonCommercial = NonCommercial {
    name: "CC BY-NC-SA 4.0",
    url: "https://creativecommons.org/licenses/by-nc-sa/4.0/legalcode",
    summary: "Das Modell darf mit Namensnennung genutzt werden, aber nicht für kommerzielle Zwecke; Bewertungen von Auftrags- oder Berufsfotos sind kommerziell.",
    source: "https://huggingface.co/chaofengc/IQA-PyTorch-Weights",
    attribution: "TOPIQ (C. Chen, J. Mo, J. Hou, H. Wu, L. Liao, W. Sun, Q. Yan, W. Lin), IEEE TIP 2024, arXiv:2308.03060; weights cfanet_iaa_ava_swin from chaofengc/IQA-PyTorch-Weights, CC BY-NC-SA 4.0, trained on AVA; converted locally to Safetensors by graineo",
};

/// Optional third aesthetic scorer TOPIQ-IAA (Swin-B backbone, trained on AVA): non-commercial use only. The
/// checkpoint comes only from the authors' weight repository at a pinned revision; at installation it is turned into
/// Safetensors locally (safe reader without running the pickle, [`crate::pth`]), the checkpoint is removed. graineo
/// never hosts or ships the file or the conversion.
pub const TOPIQ_IAA: Definition = Definition {
    id: "topiq-iaa",
    name: "Ästhetik TOPIQ-IAA (nicht kommerziell)",
    source: Source::HuggingFace { repo: "chaofengc/IQA-PyTorch-Weights", revision: "f480f1d8f73dfa374670097cb4098d4a13704165" },
    files: &[f("cfanet_iaa_ava_swin-393b41b4.pth", TOPIQ_SOURCE, 507630813, "393b41b49c41bf0ffa43ab7e13b26f374e211085f5fe2eba3408e89c8b67f935")],
    license: "CC BY-NC-SA 4.0 (weights: chaofengc/IQA-PyTorch-Weights, model card licence; TOPIQ by C. Chen et al., trained on AVA); network implemented by graineo after the paper",
    purpose: "Ästhetik: bewertet Fotos nach den Pixeln der Vorschau (TOPIQ-IAA, nur nicht-kommerziell)",
    derived: Some(&Derived { from: TOPIQ_SOURCE, target: crate::aesthetic::topiq::FILE, size: TOPIQ_SIZE, sha256: TOPIQ_SHA, make: convert_topiq }),
    info: None,
    class: LicenseClass::NonCommercial(&TOPIQ_NC_TERMS),
};

/// The downloaded checkpoint in the module folder (consumed at installation).
const TOPIQ_SOURCE: &str = "cfanet_iaa_ava_swin.pth";
pub const TOPIQ_SIZE: u64 = 489_772_528;
pub const TOPIQ_SHA: &str = "a0cc6300c33f403703a73bf397949c86aa4e696b7fa75e4665ef32481026a6d4";

/// Checkpoint → Safetensors with the tensors the network needs (deterministic).
pub fn convert_topiq(src: &Path, out: &Path) -> Result<(), String> {
    crate::pth::to_safetensors(src, out, &crate::aesthetic::topiq::is_needed)
}

/// Neural denoising of RAWs (RawNIND UtNet2, linear variant), run by graineo's own executor (`raw::ai_denoise`). The
/// package of the darktable project bundles a Bayer and a linear variant; only the linear one is kept (it runs after
/// the classic demosaic). Not on Hugging Face: the GitHub release of darktable-ai at the commit of tag
/// `release-5.6.0`, size and SHA-256 pinned like every module.
pub const AI_DENOISE: Definition = Definition {
    id: "ai-denoise",
    name: "KI-Entrauschen (RawNIND)",
    source: Source::Release { base: "https://github.com/darktable-org/darktable-ai/releases/download", tag: "release-5.6.0" },
    files: &[f("rawdenoise-nind.dtmodel", "rawdenoise-nind.dtmodel", 57700134, "d71b5f1e727c85a359e6f74dca9e2016c9d8fc3e2f7ac3e9b347d80ceca969af")],
    license: "GPL-3.0 (code and weights: B. Brummer, UCLouvain, github.com/trougnouf/rawnind_jddc; ONNX package darktable-ai); training data RawNIND CC BY 4.0 / CC0",
    purpose: "Entwickeln: Rauschen von RAW-Fotos mit einem neuronalen Netz mindern",
    derived: Some(&Derived {
        from: "rawdenoise-nind.dtmodel",
        target: AI_DENOISE_MODEL,
        size: 31_053_823,
        sha256: "df957efadcc152c007d5d3b0917bdff9e41c0d4a0efe56584ef30b36393cd181",
        make: extract_linear_model,
    }),
    info: None,
    class: LicenseClass::Open,
};

/// Terms of the scene classes module: the weights are MIT, but they were learned on ADE20K, whose terms of use
/// (MIT CSAIL) allow non-commercial research and education only. graineo treats the module as non-commercial.
pub const SCENE_CLASSES_NC_TERMS: NonCommercial = NonCommercial {
    name: "MIT (Gewichte), ADE20K (Trainingsdaten, nur nicht-kommerziell)",
    url: "https://groups.csail.mit.edu/vision/datasets/ADE20K/terms/",
    summary: "Die Gewichte stehen unter der MIT-Lizenz. Trainiert wurden sie auf ADE20K; dessen Bedingungen erlauben nur nicht-kommerzielle Nutzung.",
    source: "https://huggingface.co/shi-labs/oneformer_ade20k_swin_tiny",
    attribution: "OneFormer (J. Jain, J. Li, M. Chiu, A. Hassani, N. Orlov, H. Shi), CVPR 2023, https://github.com/SHI-Labs/OneFormer, MIT; weights shi-labs/oneformer_ade20k_swin_tiny, trained on ADE20K (B. Zhou et al., MIT CSAIL); converted locally to Safetensors by graineo",
};

/// Optional scene classes for masks (vegetation, water, mountains, ground, buildings …): OneFormer with a Swin-T
/// backbone, trained on ADE20K (150 classes). The checkpoint comes only from the authors' Hugging Face repository at
/// a pinned revision; at installation it is turned into Safetensors locally ([`crate::pth`], no pickle is run), the
/// checkpoint is removed. graineo never hosts or ships the file or the conversion.
pub const SCENE_CLASSES: Definition = Definition {
    id: "scene-classes",
    name: "Szenenklassen (OneFormer, nicht kommerziell)",
    source: Source::HuggingFace { repo: "shi-labs/oneformer_ade20k_swin_tiny", revision: "05f2812b1eccf9909b3897777450f8d68148cafc" },
    files: &[
        f("pytorch_model.bin", SCENE_CLASSES_SOURCE, 203389501, "909b07dbf4129c2bbb8df4498e35dcd46f305e3ec45329d3ff6d4f0360de27f3"),
        f("README.md", "README.md", 3744, "728e7588013101171a2b209d5dbcc38be413cf6775e2377ddee9e0b117f73774"),
    ],
    license: "MIT (code and weights: SHI-Labs/OneFormer, model card shi-labs/oneformer_ade20k_swin_tiny); trained on ADE20K, whose terms allow non-commercial research and education only; network implemented by graineo after the paper",
    purpose: "Masken: Vegetation, Wasser, Berge, Boden, Gebäude … automatisch auswählen (nur nicht-kommerziell)",
    derived: Some(&Derived { from: SCENE_CLASSES_SOURCE, target: crate::oneformer::FILE, size: 203_032_076, sha256: "07f8e63e6f6a07cd59cea0157315f49c73e413984aef58ee2903d7dc21e021b0", make: convert_oneformer }),
    info: None,
    class: LicenseClass::NonCommercial(&SCENE_CLASSES_NC_TERMS),
};

/// The downloaded checkpoint in the module folder (consumed at installation).
const SCENE_CLASSES_SOURCE: &str = "oneformer_ade20k_swin_tiny.bin";

/// Checkpoint → Safetensors with the tensors the network needs (deterministic).
fn convert_oneformer(src: &Path, out: &Path) -> Result<(), String> {
    crate::pth::to_safetensors(src, out, &crate::oneformer::is_needed)
}

/// File of the installed denoising network in the module folder.
pub const AI_DENOISE_MODEL: &str = "model_linear.onnx";

/// Unpacks the linear variant from the downloaded package (a zip file).
fn extract_linear_model(src: &Path, out: &Path) -> Result<(), String> {
    let data = std::fs::read(src).map_err(|e| e.to_string())?;
    let bytes = zip_entry(&data, "/model_linear.onnx", 64 << 20)?;
    std::fs::write(out, bytes).map_err(|e| e.to_string())
}

/// One entry of a zip archive whose name ends with `suffix` (stored or deflated, at most `limit` bytes unpacked).
pub(crate) fn zip_entry(z: &[u8], suffix: &str, limit: usize) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let u16_at = |p: usize| z.get(p..p + 2).map(|b| u16::from_le_bytes([b[0], b[1]]) as usize).ok_or("zip: truncated");
    let u32_at = |p: usize| z.get(p..p + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize).ok_or("zip: truncated");
    // end of central directory: the last signature within the trailing comment window
    let start = z.len().saturating_sub(22 + 65535);
    let eocd = (start..z.len().saturating_sub(21)).rev().find(|&p| z[p..p + 4] == [0x50, 0x4b, 0x05, 0x06]).ok_or("zip: no directory")?;
    let (count, mut p) = (u16_at(eocd + 10)?, u32_at(eocd + 16)?);
    for _ in 0..count {
        if u32_at(p)? != 0x0201_4b50 {
            return Err("zip: damaged directory".into());
        }
        let (method, csize, usize_, nlen, xlen, clen, local) = (u16_at(p + 10)?, u32_at(p + 20)?, u32_at(p + 24)?, u16_at(p + 28)?, u16_at(p + 30)?, u16_at(p + 32)?, u32_at(p + 42)?);
        let name = z.get(p + 46..p + 46 + nlen).ok_or("zip: truncated")?;
        p += 46 + nlen + xlen + clen;
        if !String::from_utf8_lossy(name).ends_with(suffix) {
            continue;
        }
        if usize_ > limit {
            return Err("zip: entry too large".into());
        }
        if u32_at(local)? != 0x0403_4b50 {
            return Err("zip: damaged entry".into());
        }
        let off = local + 30 + u16_at(local + 26)? + u16_at(local + 28)?;
        let raw = z.get(off..off + csize).ok_or("zip: truncated")?;
        let mut out = Vec::with_capacity(usize_);
        match method {
            0 => out.extend_from_slice(raw),
            8 => {
                flate2::read::DeflateDecoder::new(raw).take(limit as u64 + 1).read_to_end(&mut out).map_err(|e| format!("zip: {e}"))?;
            }
            m => return Err(format!("zip: method {m} not supported")),
        }
        if out.len() != usize_ {
            return Err("zip: size differs".into());
        }
        return Ok(out);
    }
    Err(format!("zip: {suffix} not found"))
}

pub const ALL: [&Definition; 12] = [&TEXT, &MCLIP, &IMAGE, &CLIP_L14, &TOPIQ_IAA, &MOBILESAM, &SKY, &LAMA, &DEPTH, &DEPTH_BASE, &SCENE_CLASSES, &AI_DENOISE];

/// Modules not offered for download (Settings → Modules lists them only once installed, so they can be
/// removed; the tools that need them stay hidden without the files). Empty: LaMa was withheld for a short
/// time because its published weights carry no licence of their own (the export's model card says Apache-2.0,
/// trained on Places2); released again on the user's decision (17.11.2026), graineo does not ship or host the file.
pub const WITHHELD: [&str; 0] = [];

/// Is the module offered for download in Settings → Modules?
pub fn offered(d: &Definition) -> bool {
    !WITHHELD.contains(&d.id)
}

/// Search models (SigLIP 2): loaded and removed in Settings → Search, not on the modules page.
pub const SEARCH: [&Definition; 2] = [&SIGLIP_BASE, &SIGLIP_LARGE];

/// Where a module file is downloaded from: by the module's [`Source`]; prepared for a
/// signed module list with own mirrors (FAHRPLAN 19): such a list would set a base URL here, the
/// pinned size and SHA-256 per file stay the check.
pub fn url_for(d: &Definition, path: &str) -> String {
    // a file from another fixed source than the module's repository (e.g. a small head from the authors' GitHub)
    if path.starts_with("https://") {
        return path.to_string();
    }
    // graineo never hosts a non-commercial module: always its original source
    match mirror_base().filter(|_| non_commercial(d).is_none()) {
        Some(base) => format!("{}/{}/{}/{}", base.trim_end_matches('/'), d.id, d.revision(), path),
        None => match d.source {
            Source::HuggingFace { repo, revision } => format!("https://huggingface.co/{repo}/resolve/{revision}/{path}"),
            Source::Release { base, tag } => format!("{}/{tag}/{path}", base.trim_end_matches('/')),
        },
    }
}

/// Size limit handed to curl for a file of `size` bytes. Older curl (macOS 8.7) applies `--max-filesize` to the
/// body of a redirect too: since December 2026 Hugging Face answers small files with a 307 whose body (about 300
/// bytes) is larger than e.g. a 221-byte config.json, and the download failed. The exact size is enforced by the
/// download loop (aborts above `size`) and the checksum.
fn curl_size_limit(size: u64) -> u64 {
    size.max(64 * 1024)
}

/// Where the module comes from, for the settings and the module notes (`huggingface.co/<repo>`, or host, repository
/// and tag of a release).
pub fn source_label(d: &Definition) -> String {
    match d.source {
        Source::HuggingFace { repo, .. } => format!("huggingface.co/{repo}"),
        Source::Release { base, tag } => {
            let place = base.strip_prefix("https://").unwrap_or(base);
            format!("{} · {tag}", place.strip_suffix("/releases/download").unwrap_or(place))
        }
    }
}

/// Base URL of a mirror (`None`: Hugging Face). Not configurable yet: comes with the signed module list.
fn mirror_base() -> Option<String> {
    None
}

/// Folder the module's files are read from: its own folder, or – in a test build only – the folder of the installed
/// app when the module is installed there and not here ([`shared_folder`]).
pub fn folder(d: &Definition) -> PathBuf {
    match shared_folder(d) {
        Some(s) if status_in(d, &own_folder(d)).0 != Status::Installed => s,
        _ => own_folder(d),
    }
}

/// The module's own folder in this app's data folder: the only place it is installed to or removed from.
pub fn own_folder(d: &Definition) -> PathBuf {
    crate::semantic::modules_folder().join(d.id)
}

/// Environment variable of a test build (set by `scripts/bundle-macos.sh` with `CHANNEL=performance`): the modules
/// folder of the installed app. Modules installed there are only read (never written, verified or removed); the test
/// build loads its own copy only where it wants to change one.
pub const SHARED_ENV: &str = "GRAINEO_SHARED_MODULES";

/// The module installed in the shared modules folder of the installed app ([`SHARED_ENV`]); only for a build with its
/// own data folder (`GRAINEO_DATA_DIR`), never the own folder itself. `None`: not shared or not installed there.
pub fn shared_folder(d: &Definition) -> Option<PathBuf> {
    std::env::var_os("GRAINEO_DATA_DIR")?;
    let base = PathBuf::from(std::env::var_os(SHARED_ENV)?);
    shared_in(d, &base, &crate::semantic::modules_folder())
}

/// [`shared_folder`] with the shared and the own modules folder given (tests).
fn shared_in(d: &Definition, base: &Path, own: &Path) -> Option<PathBuf> {
    if base.as_os_str().is_empty() || !base.is_absolute() {
        return None;
    }
    let same = match (std::fs::canonicalize(base), std::fs::canonicalize(own)) {
        (Ok(a), Ok(b)) => a == b,
        _ => base == own,
    };
    let dir = base.join(d.id);
    (!same && status_in(d, &dir).0 == Status::Installed).then_some(dir)
}

/// Is the module used read-only from the installed app (installed there, not here)?
pub fn shared(d: &Definition) -> bool {
    shared_folder(d).is_some() && status_in(d, &own_folder(d)).0 != Status::Installed
}

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Missing,
    Partial,
    Installed,
}

/// State of the module where it is read from ([`folder`]): own or, in a test build, shared.
pub fn status(d: &Definition) -> (Status, u64) {
    let own = status_in(d, &own_folder(d));
    if own.0 != Status::Installed {
        if let Some(s) = shared_folder(d) {
            return status_in(d, &s);
        }
    }
    own
}

fn status_in(d: &Definition, o: &Path) -> (Status, u64) {
    let mut da = 0;
    let mut size = 0;
    let mut count = 0;
    for (target, expected, _) in d.kept() {
        count += 1;
        // a file of the wrong size counts as not present (later install repairs it)
        if let Ok(m) = std::fs::metadata(o.join(target)) {
            if m.len() == expected {
                da += 1;
                size += m.len();
            }
        }
    }
    let z = if da == count && o.join("module.json").exists() {
        Status::Installed
    } else if da == 0 {
        Status::Missing
    } else {
        Status::Partial
    };
    (z, size)
}

pub fn info(d: &Definition) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(folder(d).join("module.json")).ok()?).ok()
}

/// Full check of an installed module against the stored checksums (reads all files).
pub fn verify(d: &Definition) -> Result<(), String> {
    let o = folder(d);
    for (target, size, sha) in d.kept() {
        if !existing_checked(&o.join(target), size, Some(sha))? {
            return Err(format!("{target}: Datei fehlt oder weicht von der hinterlegten Prüfsumme ab"));
        }
    }
    Ok(())
}

/// Checks a finished download against size and SHA-256. On a deviation the file is
/// deleted and a clear message returned.
fn check_download(part: &Path, path: &str, size: u64, sha: &str) -> Result<(), String> {
    let n = std::fs::metadata(part).map_or(0, |m| m.len());
    if n != size {
        let _ = std::fs::remove_file(part);
        return Err(format!("{path}: Größe {n} statt {size} – Download verworfen"));
    }
    if crate::relocate::sha256(part)? != sha {
        let _ = std::fs::remove_file(part);
        return Err(format!("Prüfsumme von {path} weicht von der fest hinterlegten ab – Download verworfen, nichts installiert"));
    }
    Ok(())
}

/// Install. `progress(finished, total, file)`; `cancel` aborts (partial files stay
/// for resuming).
pub fn install(d: &Definition, progress: &dyn Fn(u64, u64, &str), cancel: &AtomicBool) -> Result<(), String> {
    // a non-commercial module only after the user's confirmation, and only from its original source (never a mirror)
    if non_commercial(d).is_some() && confirmation(d).is_none() {
        return Err("Nur nach Bestätigung der nicht-kommerziellen Nutzung".into());
    }
    // always into the own folder (a shared one of the installed app is never written)
    let o = own_folder(d);
    std::fs::create_dir_all(&o).map_err(|e| e.to_string())?;
    let local = std::env::var_os("GRAINEO_MODULE_SOURCE").map(PathBuf::from);
    let total: u64 = d.files.iter().map(|x| x.size).sum();
    let mut finished = 0u64;
    // derived file already there and correct: its source need not be downloaded again
    let derived_ok = match d.derived {
        Some(x) => existing_checked(&o.join(x.target), x.size, Some(x.sha256))?,
        None => false,
    };
    for mf in d.files {
        let (path, target, size, sha) = (mf.path, mf.target, mf.size, mf.sha256);
        if cancel.load(Ordering::Relaxed) {
            return Err("abgebrochen".into());
        }
        if derived_ok && d.derived.is_some_and(|x| x.from == target) {
            finished += size;
            continue;
        }
        let z = o.join(target);
        if let Some(p) = z.parent() {
            std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
        }
        if let Some(q) = local.as_ref().filter(|_| matches!(d.source, Source::Release { .. }) || path.starts_with("https://")) {
            // Test: a module (or one file of it) outside Hugging Face from a plain local folder (read-only, linked;
            // a file with its own https source under its target name)
            let rel = if path.starts_with("https://") { target } else { path };
            let real = std::fs::canonicalize(q.join(rel)).map_err(|_| format!("{rel} nicht im lokalen Ordner"))?;
            progress(finished, total.max(1), &format!("prüfe {path}"));
            if std::fs::metadata(&real).map_or(0, |m| m.len()) != size || crate::relocate::sha256(&real)? != sha {
                return Err(format!("Prüfsumme von {path} stimmt nicht"));
            }
            let _ = std::fs::remove_file(&z);
            crate::platform::pointer(&real, &z).map_err(|e| e.to_string())?;
            finished += size;
            continue;
        }
        if let Some(q) = &local {
            // Test: link an existing HF cache (read-only)
            let snap = std::fs::read_dir(q.join("hub").join(format!("models--{}", d.repo().replace('/', "--"))).join("snapshots"))
                .map_err(|e| e.to_string())?
                .flatten()
                .map(|e| e.path())
                .find(|p| p.join(path).exists())
                .ok_or(format!("{path} nicht im lokalen Cache"))?;
            let real = std::fs::canonicalize(snap.join(path)).map_err(|e| e.to_string())?;
            progress(finished, total.max(1), &format!("prüfe {path}"));
            if std::fs::metadata(&real).map_or(0, |m| m.len()) != size || crate::relocate::sha256(&real)? != sha {
                return Err(format!("Prüfsumme von {path} stimmt nicht"));
            }
            let _ = std::fs::remove_file(&z);
            crate::platform::pointer(&real, &z).map_err(|e| e.to_string())?;
            finished += std::fs::metadata(&real).map_or(0, |m| m.len());
            continue;
        }
        if existing_checked(&z, size, Some(sha))? {
            finished += size;
            continue;
        }
        let part = z.with_extension("part");
        let url = url_for(d, path);
        // https only, limited redirects, connection setup at most 20 s; curl aborts below
        // 1 KiB/s over 60 s. In addition the loop below ends a download whose partial file has not grown
        // for two minutes. Resuming (`-C -`) makes every abort harmless.
        let mut kind = sysdirs::system_command("curl")
            .args(["-sSfL", "--proto", "=https", "--proto-redir", "=https", "--max-redirs", "5", "--connect-timeout", "20", "--speed-limit", "1024", "--speed-time", "60", "--max-filesize"])
            .arg(curl_size_limit(size).to_string())
            .args(["-C", "-", "-o"])
            .arg(&part)
            .arg(&url)
            .spawn()
            .map_err(|e| format!("curl: {e}"))?;
        let mut last_size = std::fs::metadata(&part).map_or(0, |m| m.len());
        let mut last_progress = sysdirs::clock::Instant::now();
        loop {
            if let Some(st) = kind.try_wait().map_err(|e| e.to_string())? {
                if !st.success() {
                    return Err(format!("Download von {path} fehlgeschlagen (wird beim nächsten Mal fortgesetzt)"));
                }
                break;
            }
            if cancel.load(Ordering::Relaxed) {
                let _ = kind.kill();
                let _ = kind.wait();
                return Err("abgebrochen (Teildatei bleibt für die Fortsetzung)".into());
            }
            let now = std::fs::metadata(&part).map_or(0, |m| m.len());
            // more than the listed size: the server sends something else; stop and drop the partial file
            if now > size {
                let _ = kind.kill();
                let _ = kind.wait();
                let _ = std::fs::remove_file(&part);
                return Err(format!("Download von {path} größer als angegeben, abgebrochen"));
            }
            if now != last_size {
                last_size = now;
                last_progress = sysdirs::clock::Instant::now();
            } else if last_progress.elapsed() > std::time::Duration::from_secs(120) {
                let _ = kind.kill();
                let _ = kind.wait();
                return Err(format!("Download von {path} steht still (wird beim nächsten Mal fortgesetzt)"));
            }
            progress(finished + now, total, path);
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
        let n = std::fs::metadata(&part).map_or(0, |m| m.len());
        progress(finished + n, total, &format!("prüfe {path}"));
        check_download(&part, path, size, sha)?;
        std::fs::rename(&part, &z).map_err(|e| e.to_string())?;
        finished += n;
    }
    if let (Some(x), false) = (d.derived, derived_ok) {
        let (src, out) = (o.join(x.from), o.join(x.target));
        let part = out.with_extension("part");
        progress(total, total, &format!("wandle {} um", x.from));
        let _ = std::fs::remove_file(&part);
        (x.make)(&src, &part).inspect_err(|_| {
            let _ = std::fs::remove_file(&part);
        })?;
        check_download(&part, x.target, x.size, x.sha256)?;
        std::fs::rename(&part, &out).map_err(|e| e.to_string())?;
        // the source (or, in test mode, the link to it) is no longer needed
        std::fs::remove_file(&src).map_err(|e| e.to_string())?;
    }
    let meta = json!({"id": d.id, "repo": d.repo(), "revision": d.revision(), "license": d.license, "installed": crate::now(), "source": if local.is_some() { "local-cache (test)".to_string() } else { source_label(d) }, "verified": "sha256 fixed in app"});
    crate::files::write_atomic(&o.join("module.json"), serde_json::to_string_pretty(&meta).unwrap_or_default().as_bytes()).map_err(|e| e.to_string())?;
    progress(total, total, "fertig");
    Ok(())
}

pub fn remove(d: &Definition) -> Result<(), String> {
    // only the own folder (a shared one of the installed app is never touched)
    let o = own_folder(d);
    if o.exists() {
        std::fs::remove_dir_all(&o).map_err(|e| e.to_string())?;
    }
    // a confirmation of non-commercial use belongs to the installed files
    forget_non_commercial(d);
    Ok(())
}

// ───────────────────────────────────────────── Non-commercial modules

/// Key in `settings.json`: confirmations of non-commercial use, per module id `{date, revision, app}`.
const CONSENTS: &str = "nonCommercialModules";

/// Is the module offered only for non-commercial use?
pub fn non_commercial(d: &Definition) -> Option<&'static NonCommercial> {
    match d.class {
        LicenseClass::NonCommercial(t) => Some(t),
        LicenseClass::Open => None,
    }
}

/// The user's confirmation of non-commercial use for this module at its pinned revision (`None`: not confirmed, or
/// for another revision).
pub fn confirmation(d: &Definition) -> Option<Value> {
    let v = crate::settings::value(CONSENTS).get(d.id).cloned()?;
    (v.get("revision").and_then(Value::as_str) == Some(d.revision())).then_some(v)
}

/// Record that the user confirmed non-commercial use of `d` (date, model id, revision, graineo version `app`).
pub fn confirm_non_commercial(d: &Definition, app: &str) -> Result<(), String> {
    if non_commercial(d).is_none() {
        return Ok(());
    }
    let mut all = crate::settings::value(CONSENTS);
    if !all.is_object() {
        all = json!({});
    }
    all[d.id] = json!({"date": crate::now(), "model": d.id, "repo": d.repo(), "revision": d.revision(), "app": app});
    crate::settings::set_checked(CONSENTS, all)
}

/// Remove the confirmation of `d` (the module was removed).
pub fn forget_non_commercial(d: &Definition) {
    let mut all = crate::settings::value(CONSENTS);
    if let Some(o) = all.as_object_mut() {
        if o.remove(d.id).is_some() {
            crate::settings::set(CONSENTS, all);
        }
    }
}

/// Can the module be used: installed and, for a non-commercial one, confirmed.
pub fn usable(d: &Definition) -> bool {
    status(d).0 == Status::Installed && (non_commercial(d).is_none() || confirmation(d).is_some())
}

/// Even when resuming, equal size is not enough for LFS files.
fn existing_checked(p: &Path, size: u64, sha: Option<&str>) -> Result<bool, String> {
    let m = match std::fs::metadata(p) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(format!("Moduldatei nicht prüfbar: {e}")),
    };
    if !m.is_file() || m.len() != size { return Ok(false); }
    match sha {
        Some(expected) => Ok(crate::relocate::sha256(p)? == expected),
        None => Ok(true), // For non-LFS files the repository only provides the size so far.
    }
}

#[cfg(test)]
mod integrity_tests {
    use super::*;

    /// The sky module: release source, checksums in the right form, offered like any module.
    #[test]
    fn the_sky_module_is_defined_and_offered() {
        assert_eq!(SKY.source, Source::Release { base: "https://github.com/graineo/modules/releases/download", tag: "sky-eomt-s-1" });
        assert_eq!(url_for(&SKY, "eomt-s-coco-640.onnx"), "https://github.com/graineo/modules/releases/download/sky-eomt-s-1/eomt-s-coco-640.onnx");
        assert_eq!(url_for(&SKY, "LICENSE"), "https://github.com/graineo/modules/releases/download/sky-eomt-s-1/LICENSE");
        assert_eq!(source_label(&SKY), "github.com/graineo/modules · sky-eomt-s-1");
        assert!(SKY.files.iter().all(|f| f.sha256.len() == 64 && f.sha256.bytes().all(|b| b.is_ascii_hexdigit()) && f.size > 0));
        assert_eq!(SKY.installed_size(), 96030105 + 1094);
        assert!(ALL.iter().any(|d| d.id == "sky") && offered(&SKY) && offered(&MOBILESAM));
        assert_eq!(SKY.class, LicenseClass::Open);
    }

    /// Hugging Face modules keep their address, label and cache folder exactly (the second kind of source changes
    /// nothing for them).
    #[test]
    fn hugging_face_modules_keep_their_addresses() {
        let mut n = 0;
        for d in ALL.iter().chain(SEARCH.iter()) {
            if let Source::HuggingFace { repo, revision } = d.source {
                n += 1;
                for mf in d.files.iter().filter(|f| !f.path.starts_with("https://")) {
                    assert_eq!(url_for(d, mf.path), format!("https://huggingface.co/{repo}/resolve/{revision}/{}", mf.path));
                }
                assert_eq!(source_label(d), format!("huggingface.co/{repo}"));
                assert_eq!(d.repo(), repo);
                assert_eq!(d.revision(), revision);
            }
        }
        assert!(n >= 10);
        assert_eq!(url_for(&MOBILESAM, MOBILESAM.files[0].path), format!("https://huggingface.co/Acly/MobileSAM/resolve/0d3b403339b4674a82493d5e97964dd78089ddc8/{}", MOBILESAM.files[0].path));
        assert_eq!(MCLIP.repo(), "M-CLIP/XLM-Roberta-Large-Vit-B-32");
        assert_eq!(MCLIP.revision(), "5a819f3d77e25bbbf9513a6d335117a6d64fdc16");
    }

    #[test]
    fn same_size_damaged_modules_are_not_skipped() {
        let dir = std::env::temp_dir().join(format!("graineo-module-audit-{}-{}", std::process::id(), sysdirs::clock::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir(&dir).unwrap(); let p = dir.join("model");
        assert!(!existing_checked(&p, 4, None).unwrap());
        std::fs::write(&p, b"good").unwrap();
        let sha = crate::relocate::sha256(&p).unwrap();
        assert!(existing_checked(&p, 4, Some(&sha)).unwrap());
        std::fs::write(&p, b"evil").unwrap();
        assert!(!existing_checked(&p, 4, Some(&sha)).unwrap());
        assert!(!existing_checked(&p, 5, None).unwrap());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn download_with_wrong_checksum_is_discarded() {
        let dir = std::env::temp_dir().join(format!("graineo-module-hash-{}-{}", std::process::id(), sysdirs::clock::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir(&dir).unwrap();
        let p = dir.join("model.part");
        std::fs::write(&p, b"good").unwrap();
        let sha = crate::relocate::sha256(&p).unwrap();
        assert!(check_download(&p, "model", 4, &sha).is_ok());
        // same size, different content → checksum message, file removed
        std::fs::write(&p, b"evil").unwrap();
        let e = check_download(&p, "model", 4, &sha).unwrap_err();
        assert!(e.contains("Prüfsumme") && e.contains("verworfen"), "{e}");
        assert!(!p.exists());
        // wrong size → also discarded
        std::fs::write(&p, b"toolong").unwrap();
        assert!(check_download(&p, "model", 4, &sha).unwrap_err().contains("verworfen"));
        assert!(!p.exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn non_commercial_modules_need_a_confirmation() {
        crate::test_safety::own_folders();
        let d = &DEPTH_BASE;
        assert!(non_commercial(d).is_some() && non_commercial(&DEPTH).is_none());
        assert!(confirmation(d).is_none());
        // no download without confirmation
        let e = install(d, &|_, _, _| {}, &AtomicBool::new(true)).unwrap_err();
        assert!(e.contains("Bestätigung"), "{e}");
        confirm_non_commercial(d, "9.9.9").unwrap();
        let c = confirmation(d).unwrap();
        assert_eq!(c["revision"], d.revision());
        assert_eq!(c["app"], "9.9.9");
        assert_eq!(c["model"], d.id);
        assert!(c["date"].as_i64().unwrap() > 0);
        // never from a mirror: the original source
        assert!(url_for(d, "onnx/model.onnx").starts_with("https://huggingface.co/onnx-community/depth-anything-v2-base/resolve/"));
        // removing the module forgets the confirmation
        remove(d).unwrap();
        assert!(confirmation(d).is_none());
        // open modules need none
        confirm_non_commercial(&DEPTH, "9.9.9").unwrap();
        assert!(crate::settings::value(CONSENTS).get(DEPTH.id).is_none());
    }

    #[test]
    fn zip_entries_are_read() {
        // stored and deflated entries, written by hand in the zip layout
        use std::io::Write;
        let body = b"denoise weights".repeat(50);
        let mut deflated = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        deflated.write_all(&body).unwrap();
        let deflated = deflated.finish().unwrap();
        let mut z = Vec::new();
        let mut central = Vec::new();
        for (name, method, data) in [("pkg/config.json", 0u16, &b"{}"[..]), ("pkg/model_linear.onnx", 8, &deflated[..])] {
            let usize_ = if method == 0 { data.len() } else { body.len() };
            let local = z.len() as u32;
            z.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            z.extend_from_slice(&[20, 0, 0, 0]);
            z.extend_from_slice(&method.to_le_bytes());
            z.extend_from_slice(&[0; 8]);
            z.extend_from_slice(&(data.len() as u32).to_le_bytes());
            z.extend_from_slice(&(usize_ as u32).to_le_bytes());
            z.extend_from_slice(&(name.len() as u16).to_le_bytes());
            z.extend_from_slice(&0u16.to_le_bytes());
            z.extend_from_slice(name.as_bytes());
            z.extend_from_slice(data);
            central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            central.extend_from_slice(&[20, 0, 20, 0, 0, 0]);
            central.extend_from_slice(&method.to_le_bytes());
            central.extend_from_slice(&[0; 8]);
            central.extend_from_slice(&(data.len() as u32).to_le_bytes());
            central.extend_from_slice(&(usize_ as u32).to_le_bytes());
            central.extend_from_slice(&(name.len() as u16).to_le_bytes());
            central.extend_from_slice(&[0; 12]);
            central.extend_from_slice(&local.to_le_bytes());
            central.extend_from_slice(name.as_bytes());
        }
        let cd = z.len() as u32;
        z.extend_from_slice(&central);
        z.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        z.extend_from_slice(&[0, 0, 0, 0, 2, 0, 2, 0]);
        z.extend_from_slice(&(central.len() as u32).to_le_bytes());
        z.extend_from_slice(&cd.to_le_bytes());
        z.extend_from_slice(&[0, 0]);
        assert_eq!(zip_entry(&z, "/model_linear.onnx", 1 << 20).unwrap(), body);
        assert_eq!(zip_entry(&z, "/config.json", 1 << 20).unwrap(), b"{}");
        assert!(zip_entry(&z, "/missing.onnx", 1 << 20).is_err());
        assert!(zip_entry(&z, "/model_linear.onnx", 10).is_err());
        // the source of a module outside Hugging Face
        assert_eq!(url_for(&AI_DENOISE, "rawdenoise-nind.dtmodel"), "https://github.com/darktable-org/darktable-ai/releases/download/release-5.6.0/rawdenoise-nind.dtmodel");
        assert_eq!(source_label(&AI_DENOISE), "github.com/darktable-org/darktable-ai · release-5.6.0");
        assert_eq!(source_label(&LAMA), "huggingface.co/Carve/LaMa-ONNX");
    }

    #[test]
    fn small_files_survive_a_redirect_body() {
        // a 307 of Hugging Face carries about 300 bytes; the limit must not reject the redirect of a 221-byte file
        assert!(curl_size_limit(221) >= 4096);
        assert_eq!(curl_size_limit(2_241_715_472), 2_241_715_472);
    }

    #[test]
    fn definitions_are_pinned() {
        for d in ALL.iter().chain(SEARCH.iter()) {
            match d.source {
                Source::HuggingFace { revision, .. } => assert_eq!(revision.len(), 40, "{} not a commit hash", d.id),
                Source::Release { base, tag } => assert!(base.starts_with("https://") && !tag.is_empty(), "{} release source", d.id),
            }
            for mf in d.files {
                assert_eq!(mf.sha256.len(), 64);
                assert!(mf.size > 0);
            }
            if let Some(i) = d.info {
                assert_eq!(i.disk_bytes, d.installed_size(), "{}", d.id);
                assert!(i.ms_per_item > 0 && i.memory_mb > 0 && !i.quality.is_empty(), "{}", d.id);
            }
            if let LicenseClass::NonCommercial(t) = d.class {
                assert!(t.url.starts_with("https://") && t.source.starts_with("https://") && !t.summary.is_empty() && !t.attribution.is_empty(), "{}", d.id);
            }
            if let Some(x) = d.derived {
                assert_eq!(x.sha256.len(), 64, "{}", d.id);
                assert!(x.size > 0 && d.files.iter().any(|f| f.target == x.from));
            }
        }
    }
}

/// Adobe lens profiles (LCP) installed?
pub fn adobe_lcp() -> Option<PathBuf> {
    let p = sysdirs::system_data_dir()?.join("Adobe/CameraRaw/LensProfiles/1.0");
    p.is_dir().then_some(p)
}

#[cfg(test)]
mod shared_tests {
    use super::*;

    const TINY: Definition = Definition {
        id: "tiny",
        name: "Tiny",
        source: Source::HuggingFace { repo: "test/tiny", revision: "0" },
        files: &[ModuleFile { path: "m.onnx", target: "m.onnx", size: 4, sha256: "" }],
        license: "MIT",
        purpose: "",
        derived: None,
        info: None,
        class: LicenseClass::Open,
    };

    fn install_fake(dir: &Path) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join("m.onnx"), b"good").unwrap();
        std::fs::write(dir.join("module.json"), b"{}").unwrap();
    }

    /// A test build reads a module of the installed app only where it has none of its own, never its own folder as
    /// "shared", and only a complete installation.
    #[test]
    fn a_shared_module_is_used_only_when_installed_there_and_not_here() {
        let root = std::env::temp_dir().join(format!("graineo-module-shared-{}", std::process::id()));
        let (real, own) = (root.join("real"), root.join("own"));
        std::fs::create_dir_all(&own).unwrap();
        assert_eq!(shared_in(&TINY, &real, &own), None, "nothing installed in the real app");
        std::fs::create_dir_all(real.join("tiny")).unwrap();
        std::fs::write(real.join("tiny").join("m.onnx"), b"go").unwrap();
        assert_eq!(shared_in(&TINY, &real, &own), None, "partial there: not used");
        install_fake(&real.join("tiny"));
        assert_eq!(shared_in(&TINY, &real, &own), Some(real.join("tiny")));
        assert_eq!(shared_in(&TINY, &own, &own), None, "the own folder is never shared");
        assert_eq!(shared_in(&TINY, Path::new("relative"), &own), None);
        let _ = std::fs::remove_dir_all(&root);
    }
}
