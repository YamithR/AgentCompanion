# Benchmark de precisión del OCR (CER / WER)

Este documento describe cómo construir el corpus real y ejecutar `ocr-bench` (crate `crates/ac-ocr-bench`) para elegir el modelo OCR **antes de congelarlo**. La decisión sale de los datos del corpus, no de la intuición.

Candidatos:

| Motor | Qué es | Uso previsto |
|---|---|---|
| `paddle` + PP-OCRv6 **Small** | `ac-worker --role ocr` con oar-ocr y ORT (det + rec + orientación) | Motor principal (ADR-002) |
| `paddle` + PP-OCRv6 **Medium** | Mismo worker con los modelos Medium | Solo si mejora de forma clara (regla de decisión, sección 6) |
| `winocr` | Windows.Media.Ocr | Respaldo y capturas rápidas |

> Atención: nunca usar el preset `pp_structurev3()` de oar-ocr para esta prueba: trae el modelo Tiny, con 63.8 % de precisión en alfabeto latino (ADR-002). Los candidatos son Small y Medium, construidos explícitamente.

---

## 1. Qué incluir en el corpus

Objetivo: **30 a 50 páginas reales**, con la mezcla de documentos que el usuario procesará de verdad.

| Tipo | Cuántas (orientativo) | Por qué importa |
|---|---|---|
| Conocimiento de embarque (Bill of Lading, B/L) | 8–10 | Cifras, códigos UN/LOCODE, números de contenedor, mucha tipografía pequeña |
| Facturas comerciales | 8–10 | Tablas, importes, decimales con coma o punto, monedas |
| Statements of Facts (SOF) | 6–8 | Horas y fechas, tablas con muchas columnas, abreviaturas marítimas |
| Faxes con sellos y firmas | 6–8 | Ruido, sombras, texto sobre sello, bajo contraste, rotación leve |
| Páginas de dos columnas | 3–4 | Orden de lectura |
| Páginas con tablas densas | 3–4 | Separación de celdas y alineación |

Reglas de selección:

- Incluye **páginas tal como llegan**: escaneos con ruido, faxes, PDFs nativos y PDFs escaneados. No limpies ni recortes las imágenes.
- Mezcla idiomas: al menos un tercio en **inglés** y el resto en **español**. Si hay documentos en otro idioma, márcalos aparte; PP-OCRv6 los admite, pero el informe los separa.
- **Evita datos personales innecesarios.** El corpus queda en tu equipo; no lo subas a ningún servicio.
- Una página = una entrada del manifiesto. Un PDF de varias páginas aporta una entrada por página.

## 2. Cómo nombrar los ficheros

Estructura sugerida (rutas relativas al manifiesto):

```
corpus/
  manifest.json
  images/
    bl_2026_001.png          (escaneo ya convertido a PNG, 300 dpi si es posible)
    inv_2026_004.pdf         (PDF de origen; se referencia con "pdf" y "page")
    fax_sello_003.jpg
  gt/
    bl_2026_001.txt          (transcripción exacta de la página)
    inv_2026_004_p1.txt
    fax_sello_003.txt
```

Convenciones:

- Nombre del tipo y número: `bl_`, `inv_`, `sof_`, `fax_`, `tab_`, `col2_` + número de tres cifras.
- Un `.txt` de referencia por página, con el **mismo nombre base** que la imagen (o con sufijo `_p<n>` para páginas de PDF).
- Sin espacios ni tildes en los nombres de fichero; el `id` del manifiesto puede tenerlas.

## 3. Cómo escribir la transcripción de referencia (ground truth)

Esta es la parte que más pesa en el resultado. Reglas:

1. **Transcripción exacta** de lo que aparece en la página, carácter a carácter: mayúsculas, minúsculas, tildes, puntuación, guiones, barras y símbolos (`/`, `-`, `.`, `,`, `%`, `#`).
2. **Una línea por línea de texto** de la página, en orden de lectura (de arriba abajo; en dos columnas, primero toda la columna izquierda, o según el orden natural de lectura del documento, y mantenlo igual en todas las páginas).
3. **Codificación UTF-8**, con fin de línea LF. Sin BOM (el banco lo tolera, pero evítalo).
4. Lo que **no se lee** (sello ilegible, tachón): escribe lo que el ojo reconoce con razonable seguridad, o `[ilegible]`. El OCR sufre igual con ellos; pon el mismo criterio en todas las páginas.
5. **No corrijas el documento.** Si la factura tiene un error de suma, se transcribe el error.
6. Los números se transcriben tal como se imprimen (`12.450,00` y no `12450`).
7. Los espacios no cuentan: el banco colapsa los espacios antes de medir. Sí cuentan los caracteres pegados (`BL-2026/0457` no es `BL 2026 0457`).
8. Cabeceras, pies y números de página también se transcriben si son texto del documento.

Ejemplo de `gt/bl_2026_001.txt`:

```
BILL OF LADING NO. BL-2026-0458
Vessel: MV NORTHERN STAR    Port of loading: Rotterdam
Gross weight: 12,450.00 kg    Measurement: 38.5 cbm
```

Las tablas se transcriben fila a fila, con las celdas separadas por un espacio o por `|`, siempre igual en todo el corpus.

## 4. El manifiesto

`manifest.json`, con un ítem por página:

```json
{
  "items": [
    { "id": "bl_2026_001", "image": "images/bl_2026_001.png", "reference": "gt/bl_2026_001.txt", "language": "en" },
    { "id": "inv_2026_004_p1", "pdf": "images/inv_2026_004.pdf", "page": 1, "reference": "gt/inv_2026_004_p1.txt", "language": "es" }
  ]
}
```

Campos:

| Campo | Obligatorio | Descripción |
|---|---|---|
| `id` | No | Identificador en los informes. Por defecto, el nombre del fichero (y `_p<n>` en PDF). |
| `image` | Sí, si no hay `pdf` | Ruta a PNG, JPG, TIFF o BMP. |
| `pdf` + `page` | Sí, si no hay `image` | Ruta al PDF y número de página **1-based** (la página 1 es `1`). |
| `reference` | Sí | Ruta al `.txt` de transcripción. |
| `language` | No (por defecto `und`) | `es`, `en`, etc. Agrupa el resumen por idioma. |

Las rutas relativas se resuelven desde la carpeta del manifiesto. Un ítem con `image` y `page` a la vez, o sin fuente, es un error de validación y aborta el lote antes de empezar. Dos ítems con el mismo `id` también abortan el lote: el informe identifica cada ítem por su `id`.

## 5. Cómo ejecutar

Desde la raíz del repositorio. Hay que tener el worker y los recursos (`vendor/` tras `cargo xtask fetch`):

```powershell
# PP-OCRv6 Small
cargo run -p ocr-bench --release -- `
  --manifest C:\corpus\manifest.json `
  --engine paddle `
  --worker apps\desktop\src-tauri\binaries\ac-worker-x86_64-pc-windows-msvc.exe `
  --resources vendor `
  --out C:\corpus\results\small

# PP-OCRv6 Medium: requiere un worker que cargue los modelos Medium (hoy PaddleEngine solo tiene los nombres de Small; ver sección 8)
# y --out C:\corpus\results\medium

# Windows.Media.Ocr
cargo run -p ocr-bench --release -- `
  --manifest C:\corpus\manifest.json `
  --engine winocr `
  --out C:\corpus\results\winocr
```

Notas:

- `--engine paddle` lanza `ac-worker --role ocr --resources <dir>`, igual que `ac_workerhost`. Sin `--worker` y `--resources` el banco no arranca.
- `--engine winocr` reconoce el idioma indicado en `language`. Si falta el paquete de idioma (en LTSC suele estar solo `en-US`), ese ítem falla con un mensaje claro y el resto sigue. Instala el paquete en *Configuración → Hora e idioma → Idioma* antes de la prueba.
- `language: "und"` (el valor por defecto) con `--engine winocr` usa los idiomas del perfil de usuario, igual que la app. El resultado depende de ese perfil: para una medición reproducible pon el idioma explícito en cada ítem.
- Con `winocr` la imagen se decodifica a RGBA y se compone sobre blanco antes de reconocerla, con el mismo código que la app. Una PNG con fondo transparente se mide como en la app, no como negro sobre negro.
- Con PDF y `winocr`, el banco necesita el worker para renderizar la página (`--dpi`, 300 por defecto).
- Windows.Media.Ocr tiene un tamaño máximo de imagen; si una página escaneada es muy grande, el ítem falla. Anótalo en el informe, no lo ocultes.
- Ejecuta cada motor **en el mismo equipo, sin otras cargas**, y con la misma carpeta de corpus. El tiempo por página depende de la CPU.
- El primer ítem incluye la carga del modelo. El resumen calcula el tiempo medio **sin** él (`ms_mean_excluding_first`).

Salida dentro de `--out`:

| Fichero | Contenido |
|---|---|
| `results.csv` | Una fila por ítem: `index,id,language,source,ref_chars,hyp_chars,cer,wer,ms,error` |
| `summary.json` | Media, mediana y p90 de CER, WER y tiempo, general y por idioma; tiempo medio sin la primera página |
| `hyp/<NNNN>_<id>.txt` | Texto que devolvió el OCR, para revisar a mano los peores casos. `NNNN` es la posición del ítem en el manifiesto (desde 0001), así dos ids que se escriben igual en disco no se pisan |
| `worker.log` | stderr del worker (ORT, errores de carga) |

## 6. Cómo leer la tabla y la regla de decisión

La consola imprime una línea por ítem y luego el resumen:

```
id                     lang        CER        WER        ms  estado
bl_2026_001            en       1.82%      4.10%       740  ok
...
ALL                    CER media 3.10% mediana 2.40% p90 7.90% | WER media 6.20% | ok 40 fallidos 0
Tiempo medio por página (sin la primera): 910 ms
```

Definiciones (texto normalizado: Unicode NFC, espacios colapsados, **sin** cambiar mayúsculas ni puntuación; así una "ñ" guardada como n + tilde combinante cuenta igual que la precompuesta):

- **CER** (tasa de error de caracteres) = distancia de Levenshtein entre el texto del OCR y la referencia, dividida por el número de caracteres de la referencia. Un CER de 2 % significa unos 2 caracteres mal de cada 100.
- **WER** (tasa de error de palabras) = lo mismo a nivel de palabras. Es más severa con un solo carácter mal en un número.
- **Media, mediana y p90** por ítem. La **media** la distorsionan los escaneos muy malos; la **mediana** muestra la página típica; el **p90** muestra la cola, es decir, los faxes que duelen.
- Los ítems con error no entran en las estadísticas; cuéntalos aparte (`fallidos`). Un motor que falla en muchas páginas no es mejor por tener CER bajo en las que sí procesa.

**Regla de decisión** (fijada antes de ver los resultados):

> Se elige **PP-OCRv6 Small**, salvo que **Medium mejore la media de CER en más de 2 puntos porcentuales** (por ejemplo, de 4.0 % a 1.9 %) **y** el tiempo medio por página de Medium sea **menor de 3 s** en este portátil.

Consecuencias:

- Si Medium no cumple las dos condiciones, se queda Small, aunque Medium sea algo mejor.
- Si Medium cumple ambas, se usa Medium como motor principal y se revisa el tamaño del MSI (ADR-002 y riesgos del plan).
- Windows.Media.Ocr no compite por el motor principal; sirve de referencia y de respaldo. Anota su CER para documentar la diferencia.
- Compara siempre sobre **el mismo manifiesto**. Un informe sin el manifiesto y el equipo usados no es comparable.

Antes de decidir, revisa a mano las 5 peores páginas de `hyp/` con su referencia. Un CER alto por una transcripción mal hecha es un problema del corpus, no del modelo: corrígelo y repite la medición.

## 7. Sobre el corpus sintético de humo

`crates/ac-ocr-bench/fixtures/` contiene 2 páginas sintéticas (5 líneas en español y 5 en inglés) renderizadas con Arial a 34 px, con sus transcripciones y `smoke.json`. Sirven para comprobar que la cadena funciona de punta a punta. **No miden la precisión real**: el texto limpio renderizado debe dar un CER cercano a 0 %, y un resultado alto ahí indica un fallo de integración, no de modelo.

Para regenerarlo:

```powershell
cargo run -p ocr-bench -- gen-fixtures --out crates\ac-ocr-bench\fixtures
```

## 8. Pendiente para la medición real

- Medium no está soportado todavía: `apps/worker/src/ocr.rs` fija los nombres de modelo de Small (`DET_MODEL`, `REC_MODEL`). Para medirlo hace falta que el worker acepte un preset de modelos (o un `--models-dir` con esos nombres) y que el banco pase ese preset. Hasta entonces, la comparación real es Small frente a Windows.Media.Ocr.
- Reunir el corpus de 30–50 páginas del usuario (sección 1) y escribir las transcripciones (sección 3). Es trabajo manual; el banco no puede generarlo.
- Medir Small, Medium y Windows.Media.Ocr sobre el mismo manifiesto y pegar aquí el resumen de cada uno, con la fecha, el equipo y la versión de `ocr-bench`.
- Aplicar la regla de la sección 6 y registrar la decisión en `docs/decisions.md` (ADR-002).
