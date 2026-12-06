//! Geometría pura en píxeles físicos: unión de monitores, normalización de la selección,
//! recorte, búsqueda de monitor bajo un punto y conversión de píxeles BGRA a RGBA.
//!
//! Ninguna función de este módulo toca Win32, así que se prueba en cualquier plataforma.
//! Convención: un rectángulo cubre `[x, x + w)` por `[y, y + h)`; el borde derecho e inferior
//! quedan fuera. Las coordenadas son de escritorio virtual (pueden ser negativas cuando hay
//! un monitor a la izquierda o encima del primario).

use crate::{Capture, Monitor, PxRect, ScreenError};

/// DPI de referencia de Windows: 100 % de escala equivale a 96 ppp.
const DPI_BASE: u32 = 96;

impl PxRect {
    /// Borde derecho exclusivo (`x + w`), saturado para no desbordar.
    pub fn right(&self) -> i32 {
        self.x.saturating_add(self.w)
    }

    /// Borde inferior exclusivo (`y + h`), saturado para no desbordar.
    pub fn bottom(&self) -> i32 {
        self.y.saturating_add(self.h)
    }

    /// Un rectángulo sin área (ancho o alto no positivo) no cubre ningún píxel.
    pub fn is_empty(&self) -> bool {
        self.w <= 0 || self.h <= 0
    }

    /// Indica si el píxel `(x, y)` cae dentro del rectángulo.
    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }
}

/// Escala del sistema a partir de los puntos por pulgada (96 ppp = 1.0).
/// Un valor 0 se trata como 96 ppp, que es el valor por defecto cuando no hay dato.
pub fn scale_from_dpi(dpi: u32) -> f32 {
    let dpi = if dpi == 0 { DPI_BASE } else { dpi };
    dpi as f32 / DPI_BASE as f32
}

/// Rectángulo envolvente de los rectángulos completos (`rect`, no el área de trabajo) de todos
/// los monitores. Con una lista vacía devuelve el rectángulo vacío `PxRect::default()`.
pub fn union_rect(monitors: &[Monitor]) -> PxRect {
    let Some((first, rest)) = monitors.split_first() else {
        return PxRect::default();
    };
    let mut left = first.rect.x;
    let mut top = first.rect.y;
    let mut right = first.rect.right();
    let mut bottom = first.rect.bottom();
    for m in rest {
        left = left.min(m.rect.x);
        top = top.min(m.rect.y);
        right = right.max(m.rect.right());
        bottom = bottom.max(m.rect.bottom());
    }
    PxRect {
        x: left,
        y: top,
        w: right.saturating_sub(left),
        h: bottom.saturating_sub(top),
    }
}

/// Rectángulo que arrastra entre dos esquinas dadas en cualquier orden.
/// El punto final no se incluye: arrastrar de `(0, 0)` a `(10, 10)` da 10 × 10 píxeles.
/// Si ambos puntos coinciden el resultado está vacío.
pub fn normalize_selection(a: (i32, i32), b: (i32, i32)) -> PxRect {
    let x = a.0.min(b.0);
    let y = a.1.min(b.1);
    PxRect {
        x,
        y,
        w: a.0.max(b.0).saturating_sub(x),
        h: a.1.max(b.1).saturating_sub(y),
    }
}

/// Recorta `rect` al rectángulo completo del monitor (no al área de trabajo, porque la captura
/// lee el monitor entero). Devuelve `None` si no queda ningún píxel dentro.
pub fn clamp_to_monitor(rect: PxRect, monitor: &Monitor) -> Option<PxRect> {
    let left = rect.x.max(monitor.rect.x);
    let top = rect.y.max(monitor.rect.y);
    let right = rect.right().min(monitor.rect.right());
    let bottom = rect.bottom().min(monitor.rect.bottom());
    if right <= left || bottom <= top {
        return None;
    }
    Some(PxRect {
        x: left,
        y: top,
        w: right - left,
        h: bottom - top,
    })
}

/// Extrae un sub-rectángulo de una captura. `rect` va en coordenadas de la captura (origen
/// arriba a la izquierda). Es estricto: un rectángulo vacío, fuera de los límites o una captura
/// con un búfer de tamaño incorrecto producen `ScreenError::Invalid`.
pub fn crop(capture: &Capture, rect: PxRect) -> Result<Capture, ScreenError> {
    let expected = u64::from(capture.width) * u64::from(capture.height) * 4;
    if capture.rgba.len() as u64 != expected {
        return Err(ScreenError::Invalid(format!(
            "búfer de {} bytes para una captura de {}x{}",
            capture.rgba.len(),
            capture.width,
            capture.height
        )));
    }
    if rect.is_empty() {
        return Err(ScreenError::Invalid("el recorte no tiene área".to_string()));
    }
    if rect.x < 0 || rect.y < 0 {
        return Err(ScreenError::Invalid(format!(
            "el recorte empieza fuera de la captura en ({}, {})",
            rect.x, rect.y
        )));
    }
    let (x, y) = (rect.x as u64, rect.y as u64);
    let (w, h) = (rect.w as u64, rect.h as u64);
    if x + w > u64::from(capture.width) || y + h > u64::from(capture.height) {
        return Err(ScreenError::Invalid(format!(
            "el recorte {}x{} en ({x}, {y}) sale de la captura {}x{}",
            w, h, capture.width, capture.height
        )));
    }

    let src_stride = capture.width as usize * 4;
    let row_len = w as usize * 4;
    let mut rgba = Vec::with_capacity(row_len * h as usize);
    for row in y..y + h {
        let start = row as usize * src_stride + x as usize * 4;
        rgba.extend_from_slice(&capture.rgba[start..start + row_len]);
    }
    Ok(Capture {
        width: w as u32,
        height: h as u32,
        rgba,
    })
}

/// Primer monitor cuyo rectángulo completo contiene el punto `(x, y)`.
/// Un punto en el hueco entre monitores o fuera de todos devuelve `None`.
pub fn monitor_at(monitors: &[Monitor], x: i32, y: i32) -> Option<&Monitor> {
    monitors.iter().find(|m| m.rect.contains(x, y))
}

/// Convierte un búfer BGRA de 32 bpp (orden que devuelve GDI) a RGBA opaco, en su sitio.
/// Intercambia los canales R y B y fija el alfa a 255.
pub fn bgra_to_rgba(pixels: &mut [u8]) {
    for px in pixels.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
        px[3] = 255;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mon(id: &str, x: i32, y: i32, w: i32, h: i32, dpi: u32, primary: bool) -> Monitor {
        Monitor {
            id: id.to_string(),
            rect: PxRect { x, y, w, h },
            // Área de trabajo aproximada: descuenta una barra de tareas de 40 px abajo.
            work: PxRect { x, y, w, h: h - 40 },
            scale: scale_from_dpi(dpi),
            primary,
        }
    }

    /// Escenario mixto real: izquierda a 150 % con coordenadas negativas, primario a 125 %
    /// y derecha a 200 %. Las alturas y posiciones distintas cubren la unión con negativos.
    fn escenario_mixto() -> Vec<Monitor> {
        vec![
            mon("\\\\.\\DISPLAY2", -2560, -180, 2560, 1440, 144, false),
            mon("\\\\.\\DISPLAY1", 0, 0, 1920, 1080, 120, true),
            mon("\\\\.\\DISPLAY3", 1920, 0, 3840, 2160, 192, false),
        ]
    }

    fn captura(width: u32, height: u32) -> Capture {
        // Cada píxel lleva su índice en R para poder comprobar el recorte byte a byte.
        let mut rgba = Vec::with_capacity((width * height * 4) as usize);
        for i in 0..width * height {
            rgba.extend_from_slice(&[i as u8, 0, 0, 255]);
        }
        Capture { width, height, rgba }
    }

    #[test]
    fn escala_desde_dpi_cubre_125_150_200_por_ciento() {
        assert_eq!(scale_from_dpi(96), 1.0);
        assert_eq!(scale_from_dpi(120), 1.25);
        assert_eq!(scale_from_dpi(144), 1.5);
        assert_eq!(scale_from_dpi(192), 2.0);
        assert_eq!(scale_from_dpi(0), 1.0);
    }

    #[test]
    fn union_de_escenario_mixto_con_coordenadas_negativas() {
        let mons = escenario_mixto();
        assert_eq!(
            union_rect(&mons),
            PxRect {
                x: -2560,
                y: -180,
                w: 8320,
                h: 2340,
            }
        );
    }

    #[test]
    fn union_de_un_solo_monitor_es_su_rectangulo() {
        let mons = vec![mon("A", 1920, 0, 2560, 1440, 96, true)];
        assert_eq!(union_rect(&mons), mons[0].rect);
    }

    #[test]
    fn union_de_lista_vacia_es_vacio() {
        assert!(union_rect(&[]).is_empty());
    }

    #[test]
    fn union_ignora_el_area_de_trabajo() {
        // El área de trabajo es más corta, pero la unión usa el rectángulo completo.
        let mons = vec![mon("A", 0, 0, 1920, 1080, 96, true)];
        assert_eq!(union_rect(&mons).h, 1080);
    }

    #[test]
    fn normalize_en_ambos_ordenes_da_lo_mismo() {
        let directo = normalize_selection((10, 20), (50, 70));
        let inverso = normalize_selection((50, 70), (10, 20));
        assert_eq!(
            directo,
            PxRect {
                x: 10,
                y: 20,
                w: 40,
                h: 50
            }
        );
        assert_eq!(directo, inverso);
    }

    #[test]
    fn normalize_con_coordenadas_negativas() {
        assert_eq!(
            normalize_selection((-100, -50), (-20, -10)),
            PxRect {
                x: -100,
                y: -50,
                w: 80,
                h: 40,
            }
        );
    }

    #[test]
    fn normalize_de_puntos_iguales_o_en_linea_esta_vacio() {
        assert!(normalize_selection((5, 5), (5, 5)).is_empty());
        assert!(normalize_selection((0, 0), (100, 0)).is_empty());
        assert!(normalize_selection((0, 0), (0, 100)).is_empty());
    }

    #[test]
    fn clamp_con_seleccion_dentro_no_cambia() {
        let mons = escenario_mixto();
        let r = PxRect {
            x: 100,
            y: 100,
            w: 300,
            h: 200,
        };
        assert_eq!(clamp_to_monitor(r, &mons[1]), Some(r));
    }

    #[test]
    fn clamp_a_125_por_ciento_recorta_en_el_borde_del_primario() {
        let mons = escenario_mixto();
        // Arrastre de (1900, 500) a (2100, 700): cruza el borde del primario (x = 1920).
        let sel = normalize_selection((1900, 500), (2100, 700));
        assert_eq!(
            clamp_to_monitor(sel, &mons[1]),
            Some(PxRect {
                x: 1900,
                y: 500,
                w: 20,
                h: 200
            })
        );
        assert_eq!(
            clamp_to_monitor(sel, &mons[2]),
            Some(PxRect {
                x: 1920,
                y: 500,
                w: 180,
                h: 200
            })
        );
    }

    #[test]
    fn clamp_a_monitor_izquierdo_con_coordenadas_negativas() {
        let mons = escenario_mixto();
        // Selección que empieza en el monitor izquierdo (x = -3000) y cruza a x = -100.
        let sel = normalize_selection((-3000, -200), (-100, 300));
        assert_eq!(
            clamp_to_monitor(sel, &mons[0]),
            Some(PxRect {
                x: -2560,
                y: -180,
                w: 2460,
                h: 480
            })
        );
    }

    #[test]
    fn clamp_fuera_de_un_monitor_es_none() {
        let mons = escenario_mixto();
        let sel = PxRect {
            x: 5000,
            y: 5000,
            w: 100,
            h: 100,
        };
        assert_eq!(clamp_to_monitor(sel, &mons[1]), None);
    }

    #[test]
    fn clamp_solo_tocando_el_borde_es_none() {
        let mons = escenario_mixto();
        // El borde derecho del primario es x = 1920 (exclusivo): w = 10 desde x = 1920 no entra.
        let sel = PxRect {
            x: 1920,
            y: 0,
            w: 10,
            h: 10,
        };
        assert_eq!(clamp_to_monitor(sel, &mons[1]), None);
    }

    #[test]
    fn clamp_de_rectangulo_vacio_es_none() {
        let mons = escenario_mixto();
        let vacio = PxRect {
            x: 10,
            y: 10,
            w: 0,
            h: 50,
        };
        assert_eq!(clamp_to_monitor(vacio, &mons[1]), None);
    }

    #[test]
    fn clamp_usa_el_rectangulo_completo_y_no_el_area_de_trabajo() {
        let mons = escenario_mixto();
        // La franja inferior del primario (y 1040..1080) es la barra de tareas: sigue siendo válida.
        let sel = PxRect {
            x: 0,
            y: 1050,
            w: 100,
            h: 30,
        };
        assert_eq!(clamp_to_monitor(sel, &mons[1]), Some(sel));
    }

    #[test]
    fn monitor_at_respeta_el_borde_izquierdo_incluido_y_el_derecho_excluido() {
        let mons = escenario_mixto();
        assert_eq!(monitor_at(&mons, 1919, 0).map(|m| m.primary), Some(true));
        assert_eq!(
            monitor_at(&mons, 1920, 0).map(|m| m.id.as_str()),
            Some("\\\\.\\DISPLAY3")
        );
    }

    #[test]
    fn monitor_at_encuentra_monitores_con_coordenadas_negativas() {
        let mons = escenario_mixto();
        assert_eq!(
            monitor_at(&mons, -2560, -180).map(|m| m.id.as_str()),
            Some("\\\\.\\DISPLAY2")
        );
        assert_eq!(monitor_at(&mons, -1, 0).map(|m| m.id.as_str()), Some("\\\\.\\DISPLAY2"));
        assert!(monitor_at(&mons, -2561, 0).is_none());
    }

    #[test]
    fn monitor_at_en_el_hueco_entre_monitores_es_none() {
        let mons = escenario_mixto();
        // Debajo del primario (y = 1080) y a la izquierda de x = 0 no hay monitor.
        assert!(monitor_at(&mons, 0, 1080).is_none());
        assert!(monitor_at(&mons, 0, -1).is_none());
    }

    #[test]
    fn monitor_at_sin_monitores_es_none() {
        assert!(monitor_at(&[], 0, 0).is_none());
    }

    #[test]
    fn crop_extrae_el_subrectangulo_correcto() {
        // Captura 4x3: el índice del píxel (x, y) es y * 4 + x.
        let cap = captura(4, 3);
        let out = crop(&cap, PxRect { x: 1, y: 1, w: 2, h: 2 }).unwrap();
        assert_eq!((out.width, out.height), (2, 2));
        // Píxeles (1,1)=5, (2,1)=6, (1,2)=9, (2,2)=10.
        let indices: Vec<u8> = out.rgba.as_chunks::<4>().0.iter().map(|p| p[0]).collect();
        assert_eq!(indices, vec![5, 6, 9, 10]);
    }

    #[test]
    fn crop_hasta_el_borde_exacto_es_valido() {
        let cap = captura(4, 3);
        let out = crop(&cap, PxRect { x: 2, y: 1, w: 2, h: 2 }).unwrap();
        assert_eq!(out.rgba.len(), 2 * 2 * 4);
    }

    #[test]
    fn crop_fuera_de_limites_es_invalido() {
        let cap = captura(4, 3);
        assert!(matches!(
            crop(&cap, PxRect { x: 3, y: 0, w: 2, h: 1 }),
            Err(ScreenError::Invalid(_))
        ));
        assert!(matches!(
            crop(&cap, PxRect { x: 0, y: 2, w: 1, h: 2 }),
            Err(ScreenError::Invalid(_))
        ));
    }

    #[test]
    fn crop_con_origen_negativo_o_vacio_es_invalido() {
        let cap = captura(4, 3);
        assert!(matches!(
            crop(
                &cap,
                PxRect {
                    x: -1,
                    y: 0,
                    w: 2,
                    h: 2
                }
            ),
            Err(ScreenError::Invalid(_))
        ));
        assert!(matches!(
            crop(&cap, PxRect { x: 0, y: 0, w: 0, h: 2 }),
            Err(ScreenError::Invalid(_))
        ));
    }

    #[test]
    fn crop_con_bufer_de_tamano_incorrecto_es_invalido() {
        let cap = Capture {
            width: 2,
            height: 2,
            rgba: vec![0; 15],
        };
        assert!(matches!(
            crop(&cap, PxRect { x: 0, y: 0, w: 1, h: 1 }),
            Err(ScreenError::Invalid(_))
        ));
    }

    #[test]
    fn crop_de_captura_a_200_por_ciento_conserva_pixeles_fisicos() {
        // Un monitor a 200 % con rectángulo físico 4x2: el recorte trabaja en píxeles físicos.
        let m = mon("D", 1920, 0, 4, 2, 192, false);
        let cap = captura(4, 2);
        // Selección de escritorio que sobresale por la izquierda: se recorta al monitor.
        let sel = clamp_to_monitor(
            PxRect {
                x: 1921,
                y: -5,
                w: 3,
                h: 7,
            },
            &m,
        )
        .unwrap();
        assert_eq!(
            sel,
            PxRect {
                x: 1921,
                y: 0,
                w: 3,
                h: 2
            }
        );
        // Coordenadas relativas al origen del monitor para recortar la captura.
        let rel = PxRect {
            x: sel.x - m.rect.x,
            y: sel.y - m.rect.y,
            w: sel.w,
            h: sel.h,
        };
        let out = crop(&cap, rel).unwrap();
        assert_eq!((out.width, out.height), (3, 2));
        // Píxel (1, 0) de la captura 4x2 tiene índice 1.
        assert_eq!(out.rgba[0], 1);
    }

    #[test]
    fn bgra_a_rgba_intercambia_canales_y_fija_alfa() {
        let mut px = vec![1, 2, 3, 0, 10, 20, 30, 40];
        bgra_to_rgba(&mut px);
        assert_eq!(px, vec![3, 2, 1, 255, 30, 20, 10, 255]);
    }
}
