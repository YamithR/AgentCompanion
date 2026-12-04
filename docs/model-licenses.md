# Licencias de modelos y componentes nativos

`cargo deny` y `cargo about` solo ven las crates Rust. Este documento cubre lo que el MSI distribuye **fuera** del grafo de Cargo. El texto que se instala con la app está en [`licenses/MODELS-NOTICE.txt`](../licenses/MODELS-NOTICE.txt); los textos completos de licencia que publica cada proveedor los copia `cargo xtask fetch` a `vendor/licenses/` y el MSI los instala en `licenses\`.

| Componente | Dónde se instala | Licencia | Obligaciones | Fuente |
|---|---|---|---|---|
| PaddleOCR PP-OCRv6 Small (det, rec, `ppocrv6_dict.txt`) + orientación de página/línea | `models\ocr\` | Apache-2.0 | Incluir la licencia y avisos; indicar cambios (exportación a ONNX, pesos sin cambios). | https://github.com/PaddlePaddle/PaddleOCR |
| OPUS-MT es-en / en-es (Helsinki-NLP) | `models\mt\{es-en,en-es}\` | **CC BY 4.0** (las fichas de Hugging Face dicen Apache-2.0; se cumple la más exigente) | **Atribución** visible (Acerca de + MODELS-NOTICE), enlace a la licencia, indicar cambios (conversión a CTranslate2 int8). | https://github.com/Helsinki-NLP/Opus-MT |
| PDFium (`pdfium.dll`, bblanchon/pdfium-binaries) | raíz de instalación | BSD-3-Clause (+ Apache-2.0 en partes) | Incluir copyright y licencia, **y** las de los componentes incluidos: FreeType, libjpeg-turbo, libpng, zlib, lcms2, OpenJPEG, libtiff, Abseil, ICU, AGG. Copiar el `LICENSE` del paquete binario. | https://github.com/bblanchon/pdfium-binaries |
| ONNX Runtime (`onnxruntime.dll`) | raíz de instalación | MIT | Incluir copyright, licencia y `ThirdPartyNotices.txt` del paquete. | https://github.com/microsoft/onnxruntime |
| CTranslate2 (enlazado en `ac-worker.exe` vía `ct2rs`) | dentro del worker | MIT | Incluir copyright y licencia. Según las features de compilación puede arrastrar oneDNN / ruy / cpu_features (Apache-2.0) o Intel oneMKL (Intel Simplified Software License): revisar en cada release. | https://github.com/OpenNMT/CTranslate2 |
| Microsoft Edge WebView2 Runtime (instalador offline) | se instala en el sistema si falta | Términos de licencia de Microsoft | Redistribución permitida según la guía de distribución de WebView2; no es parte de la licencia MIT de AgentCompanion. | https://learn.microsoft.com/microsoft-edge/webview2/concepts/distribution |
| Microsoft Visual C++ Runtime (`vcruntime140.dll`, `msvcp140.dll`, …) | raíz de instalación | Términos de Visual Studio ("Distributable Code") | Redistribuir solo los archivos listados como redistribuibles, sin modificar. | Visual Studio `redist.txt` |

## Excluidos por licencia

| Componente | Licencia | Motivo |
|---|---|---|
| MuPDF / PyMuPDF (`mupdf`, `fitz`) | AGPL-3.0 | Copyleft de red; `deny.toml` prohíbe `mupdf*`. |
| `html2md` | GPL-3.0 | Copyleft; se usa `htmd`. |
| NLLB (Meta) | CC-BY-NC-4.0 | Prohíbe uso comercial. |
| `kreuzberg` 4.x | — | Fin de LTS (no es un problema de licencia). |
| `xberg` | — | Inestable y descarga fuentes al compilar; solo referencia de heurísticas. |
| Preset Tiny de PaddleOCR (`pp_structurev3()`) | Apache-2.0 | No es de licencia: precisión latina 63,8 %. Ver ADR-002. |

## Crates Rust

- Política: `deny.toml` → `[licenses].allow` = MIT, MIT-0, Apache-2.0, Apache-2.0 WITH LLVM-exception, BSD-2-Clause, BSD-3-Clause, ISC, Zlib, Unicode-3.0, MPL-2.0, CC0-1.0, BSL-1.0, Unlicense, CDLA-Permissive-2.0. Cualquier otra (GPL/LGPL/AGPL incluidas) falla. `OpenSSL` solo se añadiría como excepción por crate si aparece (p. ej. `ring` antiguo).
- MPL-2.0 es copyleft **por archivo**: se permite porque solo se usa sin modificar el código fuente de esas crates; si se modifican, hay que publicar esos archivos.
- `about.toml` → `accepted` debe ser la misma lista. Generación:
  ```powershell
  cargo install cargo-about --locked --features cli
  cargo about generate about.hbs -o THIRD-PARTY-NOTICES.txt
  ```
- En el release de CI, `THIRD-PARTY-NOTICES.txt` y `licenses/MODELS-NOTICE.txt` se copian a `vendor/licenses/` antes de `tauri build`, y el MSI los instala en `licenses\`. La ventana "Acerca de" los muestra.

## Checklist por release

- [ ] `cargo deny check licenses` en verde.
- [ ] `THIRD-PARTY-NOTICES.txt` regenerado.
- [ ] Versiones y SHA-256 de `pdfium.dll`, `onnxruntime.dll` y modelos coinciden con el manifiesto de `xtask fetch`; sus `LICENSE`/`ThirdPartyNotices` están en `vendor/licenses/`.
- [ ] Atribución OPUS-MT visible en "Acerca de".
- [ ] Revisar features de CTranslate2 (¿MKL?) y actualizar MODELS-NOTICE si cambian.
