//! Animated piping and instrumentation diagram of the pressure-fed system,
//! drawn with the egui painter from the feed run at the playback time.

use eframe::egui::{
    self, Align2, Color32, FontId, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Vec2,
};
use rise_core::feed::{FeedInput, FeedSeries, Pressurization};

const OX: Color32 = Color32::from_rgb(90, 160, 255);
const FUEL: Color32 = Color32::from_rgb(255, 170, 60);
const GAS: Color32 = Color32::from_rgb(170, 170, 190);

fn bar(v: f64) -> String {
    format!("{:.1} bar", v / 1e5)
}

/// Draw the P&ID at sample `k` of the feed run; `phase` (seconds, wall clock)
/// animates the flow dashes.
pub fn show(ui: &mut egui::Ui, input: &FeedInput, s: &FeedSeries, k: usize, phase: f32) {
    let w = ui.available_width().max(500.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 330.0), Sense::hover());
    let p = ui.painter_at(rect);
    let text = ui.visuals().text_color();
    let weak = ui.visuals().weak_text_color();
    let pipe = ui.visuals().widgets.noninteractive.fg_stroke.color;
    let f = FontId::proportional(12.0);
    let at = |fx: f32, fy: f32| {
        Pos2::new(
            rect.left() + fx * rect.width(),
            rect.top() + fy * rect.height(),
        )
    };
    let k = k.min(s.len().saturating_sub(1));

    // pressurant
    let regulated = matches!(
        input.oxidizer.pressurization,
        Pressurization::Regulated { .. }
    );
    let bottle = Rect::from_center_size(at(0.08, 0.5), Vec2::new(48.0, 110.0));
    if regulated {
        p.rect(
            bottle,
            20.0,
            GAS.gamma_multiply(0.25),
            Stroke::new(1.5, GAS),
            StrokeKind::Inside,
        );
        p.text(
            bottle.center(),
            Align2::CENTER_CENTER,
            "He",
            f.clone(),
            text,
        );
        p.text(
            bottle.center_bottom() + Vec2::new(0.0, 6.0),
            Align2::CENTER_TOP,
            "regulated",
            f.clone(),
            weak,
        );
        let reg = at(0.17, 0.5);
        p.line_segment([bottle.right_center(), reg], Stroke::new(2.0, GAS));
        p.circle(reg, 10.0, GAS.gamma_multiply(0.2), Stroke::new(1.5, GAS));
        p.text(reg, Align2::CENTER_CENTER, "R", f.clone(), text);
        for ty in [0.22, 0.78] {
            p.line_segment(
                [reg, Pos2::new(reg.x, at(0.0, ty).y)],
                Stroke::new(2.0, GAS),
            );
            p.line_segment(
                [Pos2::new(reg.x, at(0.0, ty).y), at(0.24, ty)],
                Stroke::new(2.0, GAS),
            );
        }
    } else {
        p.text(
            at(0.12, 0.5),
            Align2::CENTER_CENTER,
            "blowdown\n(ullage only)",
            f.clone(),
            weak,
        );
    }

    // tanks
    let tank =
        |ty: f32, name: &str, col: Color32, liquid: f64, total: f64, ullage_v0: f64, pt: f64| {
            let r = Rect::from_center_size(at(0.30, ty), Vec2::new(90.0, 120.0));
            p.rect(
                r,
                14.0,
                Color32::TRANSPARENT,
                Stroke::new(1.5, pipe),
                StrokeKind::Inside,
            );
            let frac = (liquid / total).clamp(0.0, 1.0) as f32;
            let fill = Rect::from_min_max(
                Pos2::new(r.left() + 3.0, r.bottom() - 3.0 - frac * (r.height() - 6.0)),
                r.right_bottom() - Vec2::new(3.0, 3.0),
            );
            p.rect_filled(fill, 10.0, col.gamma_multiply(0.55));
            p.text(
                r.center_top() + Vec2::new(0.0, 6.0),
                Align2::CENTER_TOP,
                name,
                f.clone(),
                text,
            );
            p.text(
                r.right_top() + Vec2::new(6.0, 0.0),
                Align2::LEFT_TOP,
                format!(
                    "{}\n{:.1} L left\nullage {:.1} L",
                    bar(pt),
                    liquid * 1e3,
                    (total - liquid) * 1e3
                ),
                f.clone(),
                weak,
            );
            let _ = ullage_v0;
            r
        };
    let ox_t = tank(
        0.22,
        "OX",
        OX,
        s.ox_liquid_m3[k],
        input.oxidizer.tank_volume_m3,
        0.0,
        s.ox_tank_pressure_pa[k],
    );
    let fu_t = tank(
        0.78,
        "FUEL",
        FUEL,
        s.fuel_liquid_m3[k],
        input.fuel.tank_volume_m3,
        0.0,
        s.fuel_tank_pressure_pa[k],
    );

    // chamber
    let ch = Rect::from_center_size(at(0.84, 0.5), Vec2::new(70.0, 90.0));
    let inj_x = ch.left() - 4.0;
    let valve_x = at(0.60, 0.0).x;
    let pc = s.chamber_pressure_pa[k];
    let pc_max = s.chamber_pressure_pa.iter().cloned().fold(1.0, f64::max);
    let glow = (pc / pc_max).clamp(0.0, 1.0) as f32;
    p.rect(
        ch,
        8.0,
        Color32::from_rgb(255, 120, 40).gamma_multiply(0.15 + 0.6 * glow),
        Stroke::new(1.5, pipe),
        StrokeKind::Inside,
    );
    // nozzle
    let throat = Pos2::new(ch.right() + 18.0, ch.center().y);
    p.add(Shape::line(
        vec![
            ch.right_top() + Vec2::new(0.0, 10.0),
            throat - Vec2::new(0.0, 10.0),
            throat + Vec2::new(40.0, -34.0),
        ],
        Stroke::new(1.5, pipe),
    ));
    p.add(Shape::line(
        vec![
            ch.right_bottom() - Vec2::new(0.0, 10.0),
            throat + Vec2::new(0.0, 10.0),
            throat + Vec2::new(40.0, 34.0),
        ],
        Stroke::new(1.5, pipe),
    ));
    if glow > 0.05 {
        for i in 0..6 {
            let t = ((phase * 3.0 + i as f32 / 6.0) % 1.0) * 50.0;
            p.circle_filled(
                throat + Vec2::new(t + 4.0, 0.0),
                3.0 + t * 0.12,
                Color32::from_rgb(255, 170, 60).gamma_multiply(glow * (1.0 - t / 60.0)),
            );
        }
    }
    p.text(
        ch.center(),
        Align2::CENTER_CENTER,
        format!("pc\n{}", bar(pc)),
        f.clone(),
        text,
    );

    // lines with valves; dashes move at a speed proportional to ṁ
    let line =
        |from: Pos2, ty: f32, col: Color32, mdot: f64, mdot_max: f64, valve: f64, label: &str| {
            let y = at(0.0, ty).y;
            let pts = [
                from,
                Pos2::new(valve_x - 14.0, y),
                Pos2::new(valve_x + 14.0, y),
                Pos2::new(inj_x, y),
                Pos2::new(inj_x, ch.center().y + if ty < 0.5 { -20.0 } else { 20.0 }),
            ];
            p.line_segment([pts[0], pts[1]], Stroke::new(3.0, col.gamma_multiply(0.5)));
            p.line_segment([pts[2], pts[3]], Stroke::new(3.0, col.gamma_multiply(0.5)));
            p.line_segment([pts[3], pts[4]], Stroke::new(3.0, col.gamma_multiply(0.5)));
            // bow-tie valve symbol, filled by opening
            let c = Pos2::new(valve_x, y);
            let fill = if valve > 0.99 {
                col
            } else if valve > 0.0 {
                col.gamma_multiply(0.5)
            } else {
                Color32::TRANSPARENT
            };
            p.add(Shape::convex_polygon(
                vec![c + Vec2::new(-14.0, -9.0), c, c + Vec2::new(-14.0, 9.0)],
                fill,
                Stroke::new(1.5, pipe),
            ));
            p.add(Shape::convex_polygon(
                vec![c + Vec2::new(14.0, -9.0), c + Vec2::new(14.0, 9.0), c],
                fill,
                Stroke::new(1.5, pipe),
            ));
            p.text(
                c + Vec2::new(0.0, -14.0),
                Align2::CENTER_BOTTOM,
                format!("{label} {:.0}%", valve * 100.0),
                f.clone(),
                weak,
            );
            p.text(
                Pos2::new((c.x + inj_x) / 2.0, y + 8.0),
                Align2::CENTER_TOP,
                format!("{mdot:.3} kg/s"),
                f.clone(),
                text,
            );
            if mdot > 0.0 {
                let speed = (mdot / mdot_max.max(1e-9)) as f32 * 120.0;
                for seg in [(pts[0], pts[1]), (pts[2], pts[3])] {
                    let len = seg.1.x - seg.0.x;
                    let mut d = (phase * speed) % 18.0;
                    while d < len {
                        let a = Pos2::new(seg.0.x + d, y);
                        p.line_segment([a, a + Vec2::new(7.0, 0.0)], Stroke::new(3.0, col));
                        d += 18.0;
                    }
                }
            }
        };
    let mo_max = s.ox_mass_flow_kg_s.iter().cloned().fold(0.0, f64::max);
    let mf_max = s.fuel_mass_flow_kg_s.iter().cloned().fold(0.0, f64::max);
    line(
        ox_t.right_center(),
        0.22,
        OX,
        s.ox_mass_flow_kg_s[k],
        mo_max,
        s.ox_valve[k],
        "MOV",
    );
    line(
        fu_t.right_center(),
        0.78,
        FUEL,
        s.fuel_mass_flow_kg_s[k],
        mf_max,
        s.fuel_valve[k],
        "MFV",
    );
    p.text(
        Pos2::new(inj_x - 6.0, ch.center().y),
        Align2::RIGHT_CENTER,
        "inj",
        f.clone(),
        weak,
    );
    p.text(
        rect.right_top() + Vec2::new(-6.0, 4.0),
        Align2::RIGHT_TOP,
        format!("t = {:.3} s   O/F = {:.2}", s.time_s[k], s.mixture_ratio(k)),
        FontId::proportional(14.0),
        text,
    );
}
