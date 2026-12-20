//! 面板与卡片独立定尺寸，切换分组或筛选结果不改变高度。
use super::types::ClipboardSettings;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PanelLayout {
    pub width: f64,
    pub height: f64,
    pub x: f64,
    pub y: f64,
    pub columns: u32,
    pub row_height: f64,
    pub visible_rows: u8,
    pub min_height: f64,
    pub max_height: f64,
}

pub const TOOLBAR_H: f64 = 58.0;
pub const CONTENT_PAD_V: f64 = 20.0;
pub const GRID_GAP: f64 = 24.0;

const CHROME: f64 = TOOLBAR_H + CONTENT_PAD_V + 2.;
const PRESETS: [(u16, u16); 7] = [
    (150, 142),
    (170, 162),
    (198, 190),
    (225, 225),
    (282, 264),
    (356, 306),
    (480, 362),
];

pub fn panel_width(screen_width: f64) -> f64 {
    screen_width.max(280.)
}

fn column_count(width: f64, settings: &ClipboardSettings) -> u32 {
    let target = card_size(settings).0;
    // Include the trailing gap in both widths. CSS distributes the remainder.
    let available = width - 42. + GRID_GAP;
    let count = available / (target + GRID_GAP);
    let columns = if settings.card_size == 8 {
        count.floor()
    } else {
        count.round()
    };
    // A 1512px screen fits nine 142px cards at the smallest preset.
    columns
        .min((available / (142. + GRID_GAP)).floor())
        .clamp(1., 12.) as u32
}

fn card_size(settings: &ClipboardSettings) -> (f64, f64) {
    let (w, h) = match settings.card_size {
        8 => (
            settings.card_width.clamp(144, 640),
            settings.card_height.clamp(100, 400),
        ),
        1..=7 => PRESETS[settings.card_size as usize - 1],
        _ => PRESETS[3],
    };
    (w.into(), h.into())
}

/// 屏幕左上逻辑坐标，底边贴屏幕底，x 通栏。
pub fn panel_origin(
    screen_x: f64,
    screen_y: f64,
    _screen_w: f64,
    screen_h: f64,
    _layout_w: f64,
    layout_h: f64,
) -> (f64, f64) {
    let x = screen_x;
    let y = screen_y + screen_h - layout_h;
    (x, y.max(screen_y))
}

pub fn compute_panel_layout(
    screen_x: f64,
    screen_y: f64,
    screen_w: f64,
    screen_h: f64,
    settings: &ClipboardSettings,
    _item_count: u32,
) -> PanelLayout {
    let width = panel_width(screen_w);
    let columns = column_count(width, settings);
    let ideal = card_size(settings).1;
    let max_height = (screen_h - 32.).floor().max(1.);
    let min_height = (CHROME + ideal).min(max_height);
    let requested = if settings.panel_height == 0 {
        // 单行紧贴卡片，旧版多行设置沿用原有的高度基准。
        let rows = settings.panel_rows.clamp(1, 4);
        let row = if rows == 1 || settings.card_size == 4 {
            ideal
        } else {
            140.
        };
        CHROME - GRID_GAP + f64::from(rows) * (row + GRID_GAP)
    } else {
        f64::from(settings.panel_height)
    };
    let height = requested.clamp(min_height, max_height);
    let mut row_height = ideal.min((height - CHROME).max(1.));
    // 矮屏的适中档尽量保留旧设置的完整行数，手动高度不参与。
    if settings.panel_height == 0 && settings.card_size == 4 && height < requested {
        let available = height - CHROME + GRID_GAP;
        let rows = (available / (146. + GRID_GAP))
            .floor()
            .clamp(1., f64::from(settings.panel_rows.clamp(1, 4)));
        row_height = row_height.min((available / rows - GRID_GAP).floor().max(1.));
    }
    let visible_rows = ((height - CHROME) / (row_height + GRID_GAP)).ceil().max(1.) as u8;
    let (x, y) = panel_origin(screen_x, screen_y, screen_w, screen_h, width, height);
    PanelLayout {
        width,
        height,
        x,
        y,
        columns,
        row_height,
        visible_rows,
        min_height,
        max_height,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fresh_panel_fits_six_square_cards_in_one_row() {
        let settings = ClipboardSettings::default();
        assert_eq!(settings.panel_height, 329);
        let layout = compute_panel_layout(0., 0., 1512., 982., &settings, 100);
        assert_eq!((layout.height, layout.visible_rows), (329., 1));
        assert_eq!((layout.columns, layout.row_height), (6, 225.));
        assert_eq!(GRID_GAP, 24.);
        assert_eq!(6. * layout.row_height + 5. * GRID_GAP + 42., layout.width);
        assert_eq!(layout.y + layout.height, 982.);
    }

    #[test]
    fn one_row_tracks_the_selected_card_height() {
        for card_size in 1..=8 {
            let settings = ClipboardSettings {
                panel_rows: 1,
                panel_height: 0,
                card_size,
                card_height: 103,
                ..Default::default()
            };
            let l = compute_panel_layout(0., 0., 1512., 982., &settings, 50);
            assert_eq!(l.visible_rows, 1);
            assert_eq!(l.height, CHROME + l.row_height);
        }
    }

    #[test]
    fn panel_fits_toolbar_and_grid_without_footer_space() {
        for rows in 1..=4 {
            let l = compute_panel_layout(
                0.,
                0.,
                1512.,
                1200.,
                &ClipboardSettings {
                    panel_rows: rows,
                    panel_height: 0,
                    ..Default::default()
                },
                50,
            );
            assert_eq!(l.row_height, 225.);
            let grid = rows as f64 * l.row_height + (rows - 1) as f64 * GRID_GAP;
            assert_eq!(l.height, TOOLBAR_H + CONTENT_PAD_V + grid + 2.);
            assert_eq!(l.y + l.height, 1200.);
        }
    }

    #[test]
    fn rows_and_height_stay_fixed_across_filters() {
        for rows in 1..=4 {
            let full = compute_panel_layout(
                0.,
                0.,
                1512.,
                982.,
                &ClipboardSettings {
                    panel_rows: rows,
                    panel_height: 0,
                    ..Default::default()
                },
                500,
            );
            for count in [0, 1, 5, 6] {
                assert_eq!(
                    compute_panel_layout(
                        0.,
                        0.,
                        1512.,
                        982.,
                        &ClipboardSettings {
                            panel_rows: rows,
                            panel_height: 0,
                            ..Default::default()
                        },
                        count
                    ),
                    full
                );
            }
        }
    }

    #[test]
    fn full_width_at_1280() {
        assert_eq!(panel_width(1280.0), 1280.0);
    }

    #[test]
    fn columns_at_1280_panel() {
        assert_eq!(column_count(1280.0, &ClipboardSettings::default()), 5);
        assert_eq!(column_count(1400.0, &ClipboardSettings::default()), 6);
        assert_eq!(column_count(960.0, &ClipboardSettings::default()), 4);
        assert_eq!(column_count(1600.0, &ClipboardSettings::default()), 6);
    }

    #[test]
    fn seven_items_two_rows_at_1280() {
        let l = compute_panel_layout(
            0.0,
            0.0,
            1280.0,
            900.0,
            &ClipboardSettings {
                panel_rows: 2,
                panel_height: 0,
                ..Default::default()
            },
            7,
        );
        assert_eq!(l.columns, 5);
        assert_eq!(l.visible_rows, 2);
        assert_eq!(l.height, 80. + 2. * 225. + 24.);
    }

    #[test]
    fn bottom_flush_screen() {
        let l = compute_panel_layout(
            0.0,
            0.0,
            1280.0,
            800.0,
            &ClipboardSettings {
                panel_rows: 4,
                panel_height: 0,
                ..Default::default()
            },
            24,
        );
        assert!((l.x).abs() < 0.5);
        assert!((l.width - 1280.0).abs() < 0.5);
        assert!((l.y + l.height - 800.0).abs() < 0.5);
    }

    #[test]
    fn four_row_height_at_1280() {
        let l = compute_panel_layout(
            0.0,
            0.0,
            1280.0,
            800.0,
            &ClipboardSettings {
                panel_rows: 4,
                panel_height: 0,
                ..Default::default()
            },
            100,
        );
        assert_eq!(l.height, 768.);
        assert_eq!(l.visible_rows, 4);
        assert!(CHROME + 4. * l.row_height + 3. * GRID_GAP <= l.height);
    }

    #[test]
    fn short_display_fits_three_medium_rows_without_squashing_cards() {
        let l = compute_panel_layout(
            -960.,
            0.,
            960.,
            600.,
            &ClipboardSettings {
                panel_rows: 4,
                panel_height: 0,
                ..Default::default()
            },
            20,
        );
        assert!(l.y + l.height <= 600.);
        assert_eq!(l.height, 568.);
        assert_eq!(l.visible_rows, 3);
        assert!((146. ..=225.).contains(&l.row_height));
        assert!(CHROME + 3. * l.row_height + 2. * GRID_GAP <= l.height);
    }
}

#[cfg(test)]
mod density_tests {
    use super::*;
    use crate::clipboard::types::ClipboardSettings;

    #[test]
    fn six_columns_on_a_laptop_and_four_on_a_small_screen() {
        assert_eq!(column_count(1512., &ClipboardSettings::default()), 6);
        assert_eq!(column_count(960., &ClipboardSettings::default()), 4);
    }

    #[test]
    fn other_card_sizes_keep_their_auto_row_height_with_wider_gaps() {
        for card_size in [1, 2, 3, 5, 6, 7, 8] {
            let prefs = ClipboardSettings {
                card_size,
                panel_rows: 4,
                panel_height: 0,
                ..Default::default()
            };
            let l = compute_panel_layout(0., 0., 1512., 982., &prefs, 100);
            assert_eq!(l.height, 80. + 4. * 140. + 3. * 24.);
        }
    }

    #[test]
    fn density_and_drag_height_are_independent() {
        let heights = [142., 162., 190., 225., 264., 306., 362.];
        for (i, columns) in [9, 8, 7, 6, 5, 4, 3].into_iter().enumerate() {
            let prefs = ClipboardSettings {
                card_size: (i + 1) as u8,
                panel_height: 530,
                ..Default::default()
            };
            let l = compute_panel_layout(-1512., 20., 1512., 900., &prefs, 0);
            assert_eq!(l.columns, columns);
            assert_eq!(l.row_height, heights[i]);
            assert_eq!(l.height, 530.);
            assert_eq!(l.y + l.height, 920.);
        }
        let prefs = ClipboardSettings {
            card_size: 8,
            card_width: 190,
            card_height: 126,
            panel_height: 346,
            ..Default::default()
        };
        let l = compute_panel_layout(0., 0., 1512., 920., &prefs, 1);
        // Seven 190px cards with six 24px gaps need 1474px inside the panel.
        assert_eq!((l.columns, l.row_height, l.visible_rows), (6, 126., 2));
        assert_eq!(column_count(1516., &prefs), 7);
        let small = compute_panel_layout(0., 0., 960., 225., &prefs, 1);
        assert_eq!((small.height, small.visible_rows), (193., 1));
    }

    #[test]
    fn gap_alone_does_not_turn_a_single_strip_into_a_vertical_grid() {
        let settings = ClipboardSettings {
            panel_height: 329,
            ..Default::default()
        };
        let l = compute_panel_layout(0., 0., 1512., 920., &settings, 100);
        assert_eq!(l.visible_rows, 1);
        let taller = ClipboardSettings {
            panel_height: 330,
            ..settings
        };
        assert_eq!(
            compute_panel_layout(0., 0., 1512., 920., &taller, 100).visible_rows,
            2
        );
    }

    #[test]
    fn old_preferences_get_medium_cards_and_keep_their_height_preset() {
        let mut json = serde_json::to_value(ClipboardSettings::default()).unwrap();
        json.as_object_mut().unwrap().remove("card_size");
        json.as_object_mut().unwrap().remove("panel_height");
        json["panel_rows"] = 2.into();
        let settings: ClipboardSettings = serde_json::from_value(json).unwrap();
        let saved = serde_json::to_value(settings).unwrap();
        assert_eq!(saved["card_size"], 4);
        assert_eq!(saved["panel_height"], 0);
        assert_eq!(saved["panel_rows"], 2);
    }
}
