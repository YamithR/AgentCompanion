//! Artefactos descargados por `cargo xtask fetch`: URL fijada + SHA-256 del archivo descargado.
//!
//! Para actualizar una versión: cambiar la URL, dejar `sha256: ""`, ejecutar `cargo xtask fetch`
//! (imprime el hash calculado) y pegarlo aquí. Un hash vacío nunca debe llegar a `main`.

/// Cómo se obtienen los archivos finales a partir de la descarga.
#[derive(Clone, Copy)]
pub enum Kind {
    /// La descarga es el archivo final (`outputs[0].1`).
    File,
    /// Zip (también .nupkg): `outputs` = (ruta dentro del zip, destino en vendor/).
    Zip,
    /// .tgz: `outputs` = (ruta dentro del tar, destino). Una ruta acabada en `/` copia el directorio.
    Tgz,
}

pub struct Artifact {
    pub name: &'static str,
    pub url: &'static str,
    pub sha256: &'static str,
    /// Nombre del archivo en `vendor/.cache/`.
    pub cache_name: &'static str,
    pub kind: Kind,
    /// (origen, destino relativo a `vendor/`).
    pub outputs: &'static [(&'static str, &'static str)],
}

/// PDFium de bblanchon/pdfium-binaries. `chromium/8125` coincide con la feature `pdfium_8125`
/// de pdfium-render 0.9.6 (= `pdfium_latest`).
const PDFIUM_URL: &str =
    "https://github.com/bblanchon/pdfium-binaries/releases/download/chromium%2F8125/pdfium-win-x64.tgz";

/// ONNX Runtime CPU oficial (paquete NuGet `Microsoft.ML.OnnxRuntime`, publicado por Microsoft).
/// `ort` 2.0.0-rc.15 está construido contra la API de ORT 1.31 (feature `api-31`).
/// Nota: github.com/microsoft/onnxruntime devolvía 404 desde esta red el 2026-12-03, por eso NuGet.
const ORT_URL: &str =
    "https://api.nuget.org/v3-flatcontainer/microsoft.ml.onnxruntime/1.31.1/microsoft.ml.onnxruntime.1.31.1.nupkg";

// Modelos ONNX alojados por oar-ocr (PP-OCRv6 en la release v0.7.0; clasificadores en v0.3.0).
// OPUS-MT (Helsinki-NLP, CC-BY-4.0) convertido a CTranslate2 int8, revisiones de Hugging Face fijadas
// por commit. (`concat!` exige literales, por eso las URL base se repiten abajo.)

macro_rules! file {
    ($name:expr, $base:expr, $file:expr, $cache:expr, $dst:expr, $sha:expr) => {
        Artifact {
            name: $name,
            url: concat!($base, "/", $file),
            sha256: $sha,
            cache_name: $cache,
            kind: Kind::File,
            outputs: &[("", $dst)],
        }
    };
}

pub const ARTIFACTS: &[Artifact] = &[
    Artifact {
        name: "pdfium chromium/8125",
        url: PDFIUM_URL,
        sha256: "9a964261760cff52570aabf038ab346d3a5034dd8b30d0d5fe8861235d356b8b",
        cache_name: "pdfium-chromium-8125-win-x64.tgz",
        kind: Kind::Tgz,
        outputs: &[
            ("bin/pdfium.dll", "bin/pdfium.dll"),
            ("LICENSE", "licenses/pdfium/LICENSE"),
            ("licenses/", "licenses/pdfium/third_party/"),
        ],
    },
    Artifact {
        name: "onnxruntime 1.31.1 (cpu)",
        url: ORT_URL,
        sha256: "6871ccbc97f3d5bdb4095a1dcec33aa78d56f6ed8de5980ef5fa1d9f2e7c679a",
        cache_name: "microsoft.ml.onnxruntime.1.31.1.nupkg",
        kind: Kind::Zip,
        outputs: &[
            ("runtimes/win-x64/native/onnxruntime.dll", "bin/onnxruntime.dll"),
            ("LICENSE", "licenses/onnxruntime/LICENSE"),
            ("ThirdPartyNotices.txt", "licenses/onnxruntime/ThirdPartyNotices.txt"),
        ],
    },
    // --- OCR: PP-OCRv6 Small (NO el preset Tiny) ---
    file!(
        "ocr det v6 small",
        "https://github.com/GreatV/oar-ocr/releases/download/v0.7.0",
        "pp-ocrv6_small_det.onnx",
        "pp-ocrv6_small_det.onnx",
        "models/ocr/pp-ocrv6_small_det.onnx",
        "d73e0058b7a8086bbd57f3d10b8bcd4ff95363f67e06e2762b5e814fe9c9410e"
    ),
    file!(
        "ocr rec v6 small",
        "https://github.com/GreatV/oar-ocr/releases/download/v0.7.0",
        "pp-ocrv6_small_rec.onnx",
        "pp-ocrv6_small_rec.onnx",
        "models/ocr/pp-ocrv6_small_rec.onnx",
        "5435fd747c9e0efe15a96d0b378d5bd157e9492ed8fd80edf08f30d02fa24634"
    ),
    file!(
        "ocr dict v6",
        "https://github.com/GreatV/oar-ocr/releases/download/v0.7.0",
        "ppocrv6_dict.txt",
        "ppocrv6_dict.txt",
        "models/ocr/ppocrv6_dict.txt",
        "b5f2bfe2bdd9448429e3e82b51c789775d9b42f2403d082b00662eb77e401c5d"
    ),
    file!(
        "ocr doc orientation",
        "https://github.com/GreatV/oar-ocr/releases/download/v0.3.0",
        "pp-lcnet_x1_0_doc_ori.onnx",
        "pp-lcnet_x1_0_doc_ori.onnx",
        "models/ocr/pp-lcnet_x1_0_doc_ori.onnx",
        "bbcd6c2b43ab15d2e605455aef2cd280ab87b570824522d24a69e9298875a1ac"
    ),
    file!(
        "ocr textline orientation",
        "https://github.com/GreatV/oar-ocr/releases/download/v0.3.0",
        "pp-lcnet_x0_25_textline_ori.onnx",
        "pp-lcnet_x0_25_textline_ori.onnx",
        "models/ocr/pp-lcnet_x0_25_textline_ori.onnx",
        "fb402220f39b183d64a68cd48d4bd53267a21354b6fc39370c2a83fbdad85b10"
    ),
    // --- MT es->en ---
    file!(
        "mt es-en model.bin",
        "https://huggingface.co/CristianRojaas/opus-mt-es-en-ct2-int8/resolve/6eabf2f7d9f92dd52e38fe95c9da29f219613c19",
        "model.bin",
        "mt-es-en-model.bin",
        "models/mt/es-en/model.bin",
        "44c5adc2c680f27c14c991e5ab7f74f38b41597153f7123bc8f6455f09a3b38b"
    ),
    file!(
        "mt es-en config",
        "https://huggingface.co/CristianRojaas/opus-mt-es-en-ct2-int8/resolve/6eabf2f7d9f92dd52e38fe95c9da29f219613c19",
        "config.json",
        "mt-es-en-config.json",
        "models/mt/es-en/config.json",
        "72901fbd8abd89fb5cf4a388f26fc681f5c4c58a1e1a88b30b879f107270e7ee"
    ),
    file!(
        "mt es-en vocab",
        "https://huggingface.co/CristianRojaas/opus-mt-es-en-ct2-int8/resolve/6eabf2f7d9f92dd52e38fe95c9da29f219613c19",
        "shared_vocabulary.json",
        "mt-es-en-shared_vocabulary.json",
        "models/mt/es-en/shared_vocabulary.json",
        "5d57da3a8899ca0a45f085eff04c41553d784a981544702996001911b9dd0af1"
    ),
    file!(
        "mt es-en source.spm",
        "https://huggingface.co/CristianRojaas/opus-mt-es-en-ct2-int8/resolve/6eabf2f7d9f92dd52e38fe95c9da29f219613c19",
        "source.spm",
        "mt-es-en-source.spm",
        "models/mt/es-en/source.spm",
        "e236ee6d866b635c0142114f8647f39831f9d92534aa2aad75c942f6a78ad0e3"
    ),
    file!(
        "mt es-en target.spm",
        "https://huggingface.co/CristianRojaas/opus-mt-es-en-ct2-int8/resolve/6eabf2f7d9f92dd52e38fe95c9da29f219613c19",
        "target.spm",
        "mt-es-en-target.spm",
        "models/mt/es-en/target.spm",
        "4dd547c24816a335e7b0b2e63376a8f1b3cbfc671eda5ab808dd44fdadaa8791"
    ),
    file!(
        "mt es-en README",
        "https://huggingface.co/CristianRojaas/opus-mt-es-en-ct2-int8/resolve/6eabf2f7d9f92dd52e38fe95c9da29f219613c19",
        "README.md",
        "mt-es-en-README.md",
        "licenses/opus-mt/es-en-README.md",
        "9cc9d5938973e15d56eb76448508fe8bdfb78e9bc8ea2c459b08748c111cbf27"
    ),
    // --- MT en->es ---
    file!(
        "mt en-es model.bin",
        "https://huggingface.co/CristianRojaas/opus-mt-en-es-ct2-int8/resolve/452971fec59e5a4093f8630e55022909dc5beceb",
        "model.bin",
        "mt-en-es-model.bin",
        "models/mt/en-es/model.bin",
        "30c5c2de08329c61860777fbe471e2dd413f64adbde543b2848b5ac3b5d6f865"
    ),
    file!(
        "mt en-es config",
        "https://huggingface.co/CristianRojaas/opus-mt-en-es-ct2-int8/resolve/452971fec59e5a4093f8630e55022909dc5beceb",
        "config.json",
        "mt-en-es-config.json",
        "models/mt/en-es/config.json",
        "72901fbd8abd89fb5cf4a388f26fc681f5c4c58a1e1a88b30b879f107270e7ee"
    ),
    file!(
        "mt en-es vocab",
        "https://huggingface.co/CristianRojaas/opus-mt-en-es-ct2-int8/resolve/452971fec59e5a4093f8630e55022909dc5beceb",
        "shared_vocabulary.json",
        "mt-en-es-shared_vocabulary.json",
        "models/mt/en-es/shared_vocabulary.json",
        "5d57da3a8899ca0a45f085eff04c41553d784a981544702996001911b9dd0af1"
    ),
    file!(
        "mt en-es source.spm",
        "https://huggingface.co/CristianRojaas/opus-mt-en-es-ct2-int8/resolve/452971fec59e5a4093f8630e55022909dc5beceb",
        "source.spm",
        "mt-en-es-source.spm",
        "models/mt/en-es/source.spm",
        "4dd547c24816a335e7b0b2e63376a8f1b3cbfc671eda5ab808dd44fdadaa8791"
    ),
    file!(
        "mt en-es target.spm",
        "https://huggingface.co/CristianRojaas/opus-mt-en-es-ct2-int8/resolve/452971fec59e5a4093f8630e55022909dc5beceb",
        "target.spm",
        "mt-en-es-target.spm",
        "models/mt/en-es/target.spm",
        "e236ee6d866b635c0142114f8647f39831f9d92534aa2aad75c942f6a78ad0e3"
    ),
    file!(
        "mt en-es README",
        "https://huggingface.co/CristianRojaas/opus-mt-en-es-ct2-int8/resolve/452971fec59e5a4093f8630e55022909dc5beceb",
        "README.md",
        "mt-en-es-README.md",
        "licenses/opus-mt/en-es-README.md",
        "caf7c16e557759a57d4e30852b39a3569a7b086db2e405b385edba9d9719657a"
    ),
    // --- Licencias de los componentes nativos/modelos ---
    file!(
        "license PaddleOCR",
        "https://raw.githubusercontent.com/PaddlePaddle/PaddleOCR/v3.3.0",
        "LICENSE",
        "PaddleOCR-LICENSE",
        "licenses/paddleocr/LICENSE",
        "3840c5c0c61c294264d2dd77b8777be6ddd90121ef4e0e64abcd22edea581d6e"
    ),
    file!(
        "license oar-ocr",
        "https://raw.githubusercontent.com/GreatV/oar-ocr/v0.11.2",
        "LICENSE",
        "oar-ocr-LICENSE",
        "licenses/oar-ocr/LICENSE",
        "8a7ec3e5de8c98ead49da38ca820edb995102e95093da040b304413e37b6c607"
    ),
    file!(
        "license CTranslate2",
        "https://raw.githubusercontent.com/OpenNMT/CTranslate2/v4.7.1",
        "LICENSE",
        "CTranslate2-LICENSE",
        "licenses/ctranslate2/LICENSE",
        "54aa79d9fe3c09e67a16dcd95b9e88676405a6ec174efda31036983cf7672ecb"
    ),
    // uv (Astral) para la característica opcional «Servicio MarkItDown» del MSI: crea con Python 3.12 el
    // entorno del servicio durante la instalación. Hash: el `digest` que publica GitHub para el asset.
    Artifact {
        name: "uv 0.14.0",
        url: "https://github.com/astral-sh/uv/releases/download/0.14.0/uv-x86_64-pc-windows-msvc.zip",
        sha256: "4599e5fcab7f4eb1c1524c2ead0a95f825971b5d32015cdc22477193b4b7e27f",
        cache_name: "uv-0.14.0-x86_64-pc-windows-msvc.zip",
        kind: Kind::Zip,
        outputs: &[("uv.exe", "bin/uv.exe")],
    },
];

/// Avisos generados (no descargados).
pub const NOTICES: &[(&str, &str)] = &[
    (
        "opus-mt/NOTICE.txt",
        "OPUS-MT translation models (Spanish<->English)\n\
         ==============================================\n\
         Models: Helsinki-NLP/opus-mt-es-en and Helsinki-NLP/opus-mt-en-es\n\
         Authors: Language Technology Research Group at the University of Helsinki (Jörg Tiedemann et al.)\n\
         Source: https://github.com/Helsinki-NLP/Opus-MT  -  https://huggingface.co/Helsinki-NLP\n\
         License: Creative Commons Attribution 4.0 International (CC BY 4.0)\n\
         https://creativecommons.org/licenses/by/4.0/\n\
         \n\
         Changes: converted to the CTranslate2 format with int8 weight quantization\n\
         (conversions published at huggingface.co/CristianRojaas/opus-mt-es-en-ct2-int8 and\n\
         huggingface.co/CristianRojaas/opus-mt-en-es-ct2-int8).\n\
         \n\
         Citation: Tiedemann, J. & Thottingal, S. (2020). OPUS-MT - Building open translation\n\
         services for the World. EAMT 2020.\n",
    ),
    (
        "uv/NOTICE.txt",
        "uv (Astral Software Inc.), used by the installer to set up the optional MarkItDown service.\n\
         License: MIT OR Apache-2.0. Source: https://github.com/astral-sh/uv (release 0.14.0).\n",
    ),
    (
        "paddleocr/NOTICE.txt",
        "PaddleOCR models (PP-OCRv6 small det/rec, PP-LCNet orientation classifiers)\n\
         Copyright PaddlePaddle Authors. Licensed under the Apache License 2.0 (see LICENSE).\n\
         ONNX exports downloaded from https://github.com/GreatV/oar-ocr/releases (v0.7.0, v0.3.0).\n",
    ),
];
