//! The window's pages: Status (what the program sees and did, a field to
//! try the gesture in), Settings (the gesture, the pair, the badge, the
//! program's behaviour), Programs (the rules per exe) and Learned (what
//! the automatic switch has learned from corrections).

use std::time::{Duration, Instant};

use egui::Ui;

use crate::app::App;
use crate::engine::Trigger;
use crate::lang::Confidence;
use crate::settings::{
    INDICATOR_SIZES, IndicatorMode, Rule, RuleMode, color_of, file_name, hex_of,
};

/// Width of the combo boxes.
const COMBO: f32 = 260.0;

/// The green of the "working" light.
const WORKING: egui::Color32 = egui::Color32::from_rgb(0x3C, 0xB4, 0x4B);

pub fn status(app: &mut App, ui: &mut Ui) {
    ui.add_space(6.0);
    let (error, warn) = (ui.visuals().error_fg_color, ui.visuals().warn_fg_color);
    match app.hooks {
        Some(false) => light(
            ui,
            error,
            tr!("No keyboard hook", "Нет перехвата клавиатуры"),
            tr!(
                "The hook could not be set: the program sees no keys.",
                "Перехват не установлен: программа не видит клавиш."
            ),
        ),
        _ if crate::hook::paused() => light(
            ui,
            warn,
            tr!("Paused", "Пауза"),
            tr!(
                "Every key goes through untouched.",
                "Все клавиши проходят как есть."
            ),
        ),
        _ => {
            let how = match app.settings.trigger {
                Trigger::Off => tr!("the gesture is off", "жест выключен"),
                Trigger::DoubleShift => tr!(
                    "two taps of Shift convert the last word",
                    "два нажатия Shift переводят последнее слово"
                ),
                Trigger::DoubleCtrl => tr!(
                    "two taps of Ctrl convert the last word",
                    "два нажатия Ctrl переводят последнее слово"
                ),
                Trigger::Pause => tr!(
                    "Pause/Break converts the last word",
                    "Pause/Break переводит последнее слово"
                ),
            };
            light(ui, WORKING, tr!("Working", "Работает"), how)
        }
    }
    if app.layouts.len() < 2 {
        light(
            ui,
            warn,
            tr!("One layout", "Одна раскладка"),
            tr!(
                "Only one keyboard layout is installed: there is nothing to switch between.",
                "Установлена только одна раскладка: переключать не между чем."
            ),
        );
    }
    ui.add_space(8.0);
    egui::Grid::new("status")
        .num_columns(2)
        .spacing([16.0, 6.0])
        .show(ui, |ui| {
            ui.weak(tr!("Layout", "Раскладка"));
            let text = match app.current {
                Some((hkl, _)) => match app.layouts.iter().find(|l| l.hkl == hkl) {
                    Some(l) => format!("{} — {}", l.code, l.name),
                    None => format!("{:08x}", hkl as u32),
                },
                None => "—".to_owned(),
            };
            let outside = app.current.is_some_and(|(_, index)| index.is_none());
            ui.horizontal(|ui| {
                ui.label(text);
                if outside {
                    ui.weak(tr!("(outside the pair)", "(вне пары)"));
                }
            });
            ui.end_row();
            ui.weak(tr!("Program", "Программа"));
            let (exe, mode) = &app.foreground;
            ui.horizontal(|ui| {
                if exe.is_empty() {
                    ui.label("—");
                } else {
                    ui.label(file_name(exe)).on_hover_text(exe);
                }
                if let Some(mode) = mode {
                    ui.weak(format!("({})", mode_label(app, *mode)));
                }
            });
            ui.end_row();
            ui.weak(tr!("Pair", "Пара"));
            ui.label(format!("{} / {}", app.code(0), app.code(1)));
            ui.end_row();
        });
    ui.add_space(12.0);
    ui.strong(tr!("Try here", "Попробуйте здесь"));
    ui.add_space(4.0);
    let hint = match app.settings.trigger {
        Trigger::Off => tr!(
            "The gesture is off (the Settings page)",
            "Жест выключен (страница «Настройки»)"
        )
        .to_owned(),
        t => tr!(
            format!("Type a word in the wrong layout and {}", gesture_hint(t)),
            format!("Наберите слово не в той раскладке и {}", gesture_hint(t))
        ),
    };
    ui.add(
        egui::TextEdit::singleline(&mut app.try_text)
            .hint_text(hint)
            .desired_width(f32::INFINITY),
    );
    ui.add_space(12.0);
    ui.horizontal(|ui| {
        ui.strong(tr!("Recent conversions", "Последние преобразования"));
        ui.add_space(8.0);
        if ui
            .checkbox(&mut app.settings.keep_conversions, tr!("keep", "хранить"))
            .on_hover_text(tr!(
                "The converted words, passwords among them, kept in memory while the program runs; off, nothing of them is kept.",
                "Преобразованные слова, в том числе пароли, в памяти, пока программа работает; выключено — не хранятся вовсе."
            ))
            .changed()
            && !app.settings.keep_conversions
        {
            // Off: what was kept goes at once.
            app.conversions.clear();
        }
    });
    if app.settings.keep_conversions {
        ui.weak(tr!(
            "Kept in memory while the program runs, passwords among them; nothing is written to disk.",
            "Хранятся в памяти, пока программа работает, в том числе пароли; на диск ничего не пишется."
        ));
    } else {
        ui.weak(tr!(
            "Off: conversions are not kept, not even in memory. On, for a check, they are listed here.",
            "Выключено: преобразования не хранятся, даже в памяти. Включённые, для проверки, перечисляются здесь."
        ));
    }
    ui.add_space(4.0);
    if app.settings.keep_conversions && app.conversions.is_empty() {
        ui.label(tr!("None yet.", "Пока нет."));
    }
    egui::Grid::new("conversions")
        .num_columns(3)
        .spacing([16.0, 4.0])
        .striped(true)
        .show(ui, |ui| {
            for c in &app.conversions {
                let ago = c.at.elapsed().as_secs();
                ui.weak(if ago < 60 {
                    tr!(format!("{ago} s ago"), format!("{ago} с назад"))
                } else {
                    tr!(
                        format!("{} min ago", ago / 60),
                        format!("{} мин назад", ago / 60)
                    )
                });
                ui.horizontal(|ui| {
                    ui.label(shortened(&c.from));
                    arrow(ui);
                    ui.label(shortened(&c.to));
                });
                ui.weak(file_name(&c.exe));
                ui.end_row();
            }
        });
    if !app.conversions.is_empty() {
        // The "ago" column ticks while the page is open.
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs(1));
    }
    ui.add_space(16.0);
    let mut tracing = app.tracing();
    let label = tr!(
        "Write a trace of the keys to a file (for finding a problem)",
        "Писать трассировку клавиш в файл (для поиска проблемы)"
    );
    let path = crate::app::App::trace_path()
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    if ui
        .checkbox(&mut tracing, label)
        .on_hover_text(&path)
        .changed()
    {
        app.set_tracing(tracing);
    }
    if tracing {
        ui.weak(tr!(
            format!("Every key goes to {path} while this is on; turn it off afterwards."),
            format!("Пока включено, каждая клавиша пишется в {path}; после проверки выключите.")
        ));
    }
}

pub fn settings(app: &mut App, ui: &mut Ui) {
    ui.add_space(4.0);
    ui.strong(tr!("Conversion", "Преобразование"));
    ui.add_space(4.0);
    egui::Grid::new("gestures")
        .num_columns(2)
        .spacing([16.0, 8.0])
        .show(ui, |ui| {
            ui.label(tr!("Gesture", "Жест"));
            egui::ComboBox::from_id_salt("trigger")
                .width(COMBO)
                .selected_text(trigger_label(app.settings.trigger))
                .show_ui(ui, |ui| {
                    for t in Trigger::ALL {
                        ui.selectable_value(&mut app.settings.trigger, t, trigger_label(t));
                    }
                });
            ui.end_row();
            ui.label(tr!("Layouts", "Раскладки"));
            ui.horizontal(|ui| {
                layout_combo(app, ui, 0);
                ui.label("/");
                layout_combo(app, ui, 1);
            });
            ui.end_row();
        });
    ui.add_space(6.0);
    ui.label(tr!(
        "The gesture converts the last word into the other layout and switches to it. \
         Repeated, it puts the word back, and the layout too.",
        "Жест переводит последнее слово в другую раскладку и переключает её. \
         Повторённый, возвращает слово как было, и раскладку тоже."
    ));
    ui.add_space(12.0);
    ui.strong(tr!("Switching", "Переключение"));
    ui.add_space(4.0);
    ui.checkbox(
        &mut app.settings.caps_lock_switch,
        tr!(
            "Caps Lock switches the layout (Shift+Caps Lock is Caps Lock)",
            "Caps Lock переключает раскладку (Shift+Caps Lock — обычный Caps Lock)"
        ),
    );
    ui.add_space(12.0);
    ui.strong(tr!("Automatic switching", "Автопереключение"));
    ui.add_space(4.0);
    let supported = crate::app::langs_of(app.pair).iter().all(Option::is_some);
    ui.add_enabled_ui(supported, |ui| {
        ui.checkbox(
            &mut app.settings.auto_switch,
            tr!(
                "Convert a word typed in the wrong layout by itself, at the space after it",
                "Переводить слово, набранное не в той раскладке, самостоятельно, по пробелу после него"
            ),
        );
        if app.settings.auto_switch {
            egui::Grid::new("auto")
                .num_columns(2)
                .spacing([16.0, 8.0])
                .show(ui, |ui| {
                    ui.label(tr!("Confidence", "Уверенность"));
                    egui::ComboBox::from_id_salt("confidence")
                        .width(COMBO)
                        .selected_text(confidence_label(app.settings.auto_confidence))
                        .show_ui(ui, |ui| {
                            for c in Confidence::ALL {
                                ui.selectable_value(
                                    &mut app.settings.auto_confidence,
                                    c,
                                    confidence_label(c),
                                );
                            }
                        });
                    ui.end_row();
                });
            ui.weak(tr!(
                "A wrong guess is undone with the gesture, and that word is left alone until the program restarts. \
                 Nothing is converted in password fields and terminals, nor words with digits or the signs of a path or an address.",
                "Ошибочную замену отменяет жест, и это слово больше не трогается до перезапуска программы. \
                 В полях паролей и терминалах, а также слова с цифрами или знаками пути и адреса не переводятся."
            ));
        }
    });
    if !supported {
        ui.weak(tr!(
            "For a pair of English and Russian layouts only.",
            "Только для пары английской и русской раскладок."
        ));
    }
    ui.add_space(12.0);
    ui.strong(tr!("Indication", "Индикация"));
    ui.add_space(4.0);
    egui::Grid::new("indication")
        .num_columns(2)
        .spacing([16.0, 8.0])
        .show(ui, |ui| {
            ui.label(tr!("Badge near the caret", "Метка у курсора ввода"));
            ui.horizontal(|ui| {
                egui::ComboBox::from_id_salt("indicator")
                    .width(COMBO)
                    .selected_text(indicator_label(app.settings.indicator))
                    .show_ui(ui, |ui| {
                        for m in IndicatorMode::ALL {
                            ui.selectable_value(&mut app.settings.indicator, m, indicator_label(m));
                        }
                    });
                if ui
                    .add_enabled(
                        app.settings.indicator != IndicatorMode::Off,
                        egui::Button::new(tr!("Show", "Показать")),
                    )
                    .on_hover_text(tr!(
                        "The badge beside the pointer for a moment",
                        "Метка на миг рядом с указателем"
                    ))
                    .clicked()
                {
                    crate::hook::preview_badge();
                }
            });
            ui.end_row();
            if app.settings.indicator != IndicatorMode::Off {
                ui.label(tr!("Letters", "Буквы"));
                ui.add(
                    egui::Slider::new(&mut app.settings.indicator_size, INDICATOR_SIZES)
                        .suffix(tr!(" pt", " пт")),
                )
                .on_hover_text(tr!(
                    "The badge is shown beside the pointer while the look is chosen.",
                    "Пока вид выбирается, метка показывается рядом с указателем."
                ));
                ui.end_row();
                ui.label(tr!("Colour", "Цвет"));
                ui.horizontal(|ui| {
                    ui.checkbox(
                        &mut app.settings.indicator_colored,
                        tr!("Of the layout", "Раскладки"),
                    )
                    .on_hover_text(tr!(
                        "Off, the badge is grey, as the taskbar.",
                        "Выключено — метка серая, как панель задач."
                    ));
                    if app.settings.indicator_colored {
                        for i in 0..2 {
                            ui.add_space(6.0);
                            ui.label(app.code(i));
                            let d = crate::settings::DEFAULT_COLORS[i];
                            let mut rgb = color_of(&app.settings.indicator_colors[i])
                                .or_else(|| color_of(d))
                                .unwrap_or([0, 0, 0]);
                            if ui.color_edit_button_srgb(&mut rgb).changed() {
                                app.settings.indicator_colors[i] = hex_of(rgb);
                            }
                        }
                    }
                });
                ui.end_row();
            }
            if app.settings.indicator == IndicatorMode::OnSwitch {
                ui.label(tr!("Shown for", "Показывается"));
                let mut seconds = app.settings.indicator_ms as f32 / 1000.0;
                if ui
                    .add(
                        egui::Slider::new(&mut seconds, 0.2..=3.0)
                            .step_by(0.1)
                            .fixed_decimals(1)
                            .suffix(tr!(" s", " с")),
                    )
                    .changed()
                {
                    app.settings.indicator_ms = (seconds * 1000.0).round() as u64;
                }
                ui.end_row();
                ui.label("");
                ui.checkbox(
                    &mut app.settings.indicator_on_caret,
                    tr!(
                        "Also when the caret is placed (a click, another field or window)",
                        "Также при установке курсора (щелчок, другое поле или окно)"
                    ),
                );
                ui.end_row();
            }
        });
    ui.add_space(12.0);
    ui.strong(tr!("Start-up and window", "Запуск и окно"));
    ui.add_space(4.0);
    if ui
        .checkbox(
            &mut app.autostart,
            tr!(
                "Start with Windows (in the tray)",
                "Запускать вместе с Windows (в трее)"
            ),
        )
        .changed()
        && !crate::autostart::set(app.autostart)
    {
        app.autostart = crate::autostart::is_enabled();
    }
    ui.checkbox(
        &mut app.settings.close_to_tray,
        tr!(
            "The close button hides the window to the tray",
            "Кнопка закрытия прячет окно в трей"
        ),
    );
    ui.add_space(12.0);
    ui.collapsing(tr!("Timing", "Тайминги"), |ui| {
        egui::Grid::new("timing")
            .num_columns(2)
            .spacing([16.0, 8.0])
            .show(ui, |ui| {
                ui.label(tr!("A tap, at most", "Нажатие, не дольше"));
                ui.add(
                    egui::Slider::new(&mut app.settings.tap_ms, 50..=1000)
                        .suffix(tr!(" ms", " мс")),
                );
                ui.end_row();
                ui.label(tr!(
                    "Between the taps, at most",
                    "Между нажатиями, не дольше"
                ));
                ui.add(
                    egui::Slider::new(&mut app.settings.gap_ms, 50..=1000)
                        .suffix(tr!(" ms", " мс")),
                );
                ui.end_row();
            });
    });
}

fn layout_combo(app: &mut App, ui: &mut Ui, index: usize) {
    let current = app.code(index);
    let mut chosen: Option<crate::layout::Hkl> = None;
    egui::ComboBox::from_id_salt(("pair", index))
        .width(COMBO / 2.0 + 20.0)
        .selected_text(current)
        .show_ui(ui, |ui| {
            for l in &app.layouts {
                if ui
                    .selectable_label(l.hkl == app.pair[index], format!("{} — {}", l.code, l.name))
                    .clicked()
                {
                    chosen = Some(l.hkl);
                }
            }
        });
    if let Some(hkl) = chosen {
        let mut pair = app.pair;
        pair[index] = hkl;
        if pair[0] != pair[1] {
            app.settings.layouts = vec![crate::layout::id(pair[0]), crate::layout::id(pair[1])];
        }
    }
}

pub fn programs(app: &mut App, ui: &mut Ui) {
    ui.add_space(4.0);
    ui.label(tr!(
        "What the program does in the windows of each program, by the name of its exe.",
        "Что программа делает в окнах каждой программы, по имени её exe."
    ));
    ui.add_space(8.0);
    let mut remove = None;
    egui::Grid::new("rules")
        .num_columns(3)
        .spacing([16.0, 6.0])
        .striped(true)
        .show(ui, |ui| {
            ui.weak(tr!("Program", "Программа"));
            ui.weak(tr!("Behaviour", "Поведение"));
            ui.weak("");
            ui.end_row();
            let n = app.settings.rules.len();
            for i in 0..n {
                let exe = app.settings.rules[i].exe.clone();
                ui.label(&exe);
                let mut mode = app.settings.rules[i].mode;
                egui::ComboBox::from_id_salt(("rule", i))
                    .width(COMBO)
                    .selected_text(mode_label(app, mode))
                    .show_ui(ui, |ui| {
                        for m in RuleMode::ALL {
                            ui.selectable_value(&mut mode, m, mode_label(app, m));
                        }
                    });
                app.settings.rules[i].mode = mode;
                if crate::ui::icon_button(
                    ui,
                    crate::ui::icons::Icon::Delete,
                    false,
                    tr!("Remove", "Удалить"),
                )
                .clicked()
                {
                    remove = Some(i);
                }
                ui.end_row();
            }
        });
    if let Some(i) = remove {
        app.settings.rules.remove(i);
    }
    ui.add_space(12.0);
    ui.horizontal(|ui| {
        let field = egui::TextEdit::singleline(&mut app.new_rule)
            .hint_text("program.exe")
            .desired_width(200.0);
        let response = ui.add(field);
        let entered = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        if (ui.button(tr!("Add", "Добавить")).clicked() || entered)
            && !app.new_rule.trim().is_empty()
        {
            add_rule(app, app.new_rule.trim().to_owned());
            app.new_rule.clear();
        }
        // The programs with a window now, the one that was in front before
        // this window first; listed afresh every other second.
        if app
            .running
            .as_ref()
            .is_none_or(|(at, _)| at.elapsed() > Duration::from_secs(2))
        {
            app.running = Some((Instant::now(), crate::hook::running_programs()));
        }
        let last = file_name(&app.foreground.0).to_owned();
        let mut names: Vec<String> = app.running.as_ref().map_or_else(Vec::new, |(_, n)| n.clone());
        names.retain(|n| !n.eq_ignore_ascii_case(&last));
        if !last.is_empty() {
            names.insert(0, last);
        }
        names.retain(|n| !has_rule(app, n));
        let mut chosen = None;
        egui::ComboBox::from_id_salt("running")
            .width(COMBO)
            .selected_text(tr!("On the screen now…", "Сейчас на экране…"))
            .show_ui(ui, |ui| {
                for name in &names {
                    if ui.selectable_label(false, name).clicked() {
                        chosen = Some(name.clone());
                    }
                }
            });
        if let Some(name) = chosen {
            add_rule(app, name);
        }
    });
    ui.weak(tr!(
        "The list offers the programs that have a window now, the one that was in front before this window first.",
        "В списке программы, у которых сейчас есть окно; первой — та, что была впереди до этого окна."
    ));
}

pub fn learned(app: &mut App, ui: &mut Ui) {
    use crate::engine::LessonKind;
    ui.add_space(4.0);
    ui.label(tr!(
        "What the automatic switch has learned from corrections: a word put back after it converted it is left alone, a word converted with the gesture after it left it is converted by itself, an end corrected after a conversion is converted so.",
        "Чему автоматическое переключение научилось на исправлениях: слово, возвращённое после его перевода, не трогается; слово, переведённое жестом после того, как оно его оставило, переводится само; конец слова, исправленный после перевода, переводится так же."
    ));
    ui.add_space(8.0);
    ui.checkbox(
        &mut app.settings.remember_learned,
        tr!("Remember between runs", "Запоминать между запусками"),
    );
    let path = crate::learned::path()
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    ui.weak(if app.settings.remember_learned {
        tr!(
            format!("Kept in {path}, encrypted for this Windows user: the file is of no use to anyone else, here or on another computer."),
            format!("Хранится в {path}, зашифровано для этого пользователя Windows: другим файл бесполезен, здесь или на другом компьютере.")
        )
    } else {
        tr!(
            "Off: kept in memory only, forgotten when the program ends.",
            "Выключено: хранится только в памяти и забывается при выходе из программы."
        )
        .to_owned()
    });
    ui.add_space(8.0);
    let count = app.lessons.len();
    ui.horizontal(|ui| {
        ui.label(tr!(format!("Words: {count}"), format!("Слов: {count}")));
        ui.add_space(8.0);
        ui.add(
            egui::TextEdit::singleline(&mut app.lessons_filter)
                .hint_text(tr!("Find", "Найти"))
                .desired_width(160.0),
        );
        ui.add_space(8.0);
        ui.add_enabled_ui(count > 0, |ui| {
            ui.menu_button(tr!("Forget all…", "Забыть всё…"), |ui| {
                let text = tr!(
                    format!("Forget all {count} words"),
                    format!("Забыть все слова ({count})")
                );
                if ui.button(text).clicked() {
                    crate::hook::forget_lesson(None);
                    ui.close();
                }
            });
        });
    });
    ui.add_space(6.0);
    if count == 0 {
        ui.label(tr!("Nothing yet.", "Пока ничего."));
        return;
    }
    let filter = app.lessons_filter.trim().to_lowercase();
    let mut forget = None;
    egui::Grid::new("lessons")
        .num_columns(4)
        .spacing([16.0, 4.0])
        .striped(true)
        .show(ui, |ui| {
            ui.weak(tr!("Typed", "Набрано"));
            ui.weak(tr!("Conversion", "Перевод"));
            ui.weak(tr!("Lesson", "Урок"));
            ui.weak("");
            ui.end_row();
            // The newest first.
            for lesson in app.lessons.iter().rev() {
                if !filter.is_empty()
                    && !lesson.word.contains(&filter)
                    && !lesson.shown.contains(&filter)
                {
                    continue;
                }
                ui.label(&lesson.word);
                ui.horizontal(|ui| {
                    arrow(ui);
                    if lesson.kind == LessonKind::Leave {
                        ui.weak(&lesson.shown);
                    } else {
                        ui.label(&lesson.shown);
                    }
                });
                ui.label(match lesson.kind {
                    LessonKind::Leave => tr!("leave as typed", "не переводить"),
                    LessonKind::Convert => tr!("convert", "переводить"),
                    LessonKind::Ending(_) => tr!("the end of the word", "конец слова"),
                })
                .on_hover_text(match lesson.kind {
                    LessonKind::Leave => tr!(
                        "Put back after the automatic switch converted it: not converted by itself.",
                        "Возвращено после автоматического перевода: само не переводится."
                    ),
                    LessonKind::Convert => tr!(
                        "Converted with the gesture after the automatic switch left it: converted by itself.",
                        "Переведено жестом после того, как автоматика его оставила: переводится само."
                    ),
                    LessonKind::Ending(_) => tr!(
                        "The end corrected after a conversion: converted so, by the gesture as well.",
                        "Конец исправлен после перевода: переводится так, и жестом тоже."
                    ),
                });
                if crate::ui::icon_button(
                    ui,
                    crate::ui::icons::Icon::Delete,
                    false,
                    tr!("Forget", "Забыть"),
                )
                .clicked()
                {
                    forget = Some(lesson.clone());
                }
                ui.end_row();
            }
        });
    if let Some(lesson) = forget {
        crate::hook::forget_lesson(Some(lesson));
    }
}

/// Whether a rule for the program `exe` (a path or a file name) is there.
fn has_rule(app: &App, exe: &str) -> bool {
    let name = file_name(exe).to_lowercase();
    app.settings
        .rules
        .iter()
        .any(|r| file_name(&r.exe).to_lowercase() == name)
}

/// A rule for `exe` with the Off mode, unless there is one already.
fn add_rule(app: &mut App, exe: String) {
    if has_rule(app, &exe) {
        return;
    }
    app.settings.rules.push(Rule {
        exe: file_name(&exe).to_owned(),
        mode: RuleMode::Off,
    });
}

/// A line of the state: a round light in `color`, `title` in bold, `detail`
/// in grey after it.
fn light(ui: &mut Ui, color: egui::Color32, title: &str, detail: &str) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(14.0, 18.0), egui::Sense::hover());
        ui.painter().circle_filled(rect.center(), 5.0, color);
        ui.add_space(2.0);
        ui.label(egui::RichText::new(title).strong().size(16.0));
        ui.add_space(4.0);
        ui.weak(detail);
    });
}

/// A painted arrow (the default fonts lack "→").
fn arrow(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(14.0, 14.0), egui::Sense::hover());
    let color = ui.visuals().weak_text_color();
    crate::ui::icons::paint(
        ui.painter(),
        crate::ui::icons::Icon::Next,
        rect.center(),
        12.0,
        color,
        ui.visuals().panel_fill,
    );
}

/// A selection can be long: the first line, at most 40 characters.
fn shortened(text: &str) -> String {
    let line = text.lines().next().unwrap_or("");
    let mut out: String = line.chars().take(40).collect();
    if out.len() < text.len() {
        out.push('…');
    }
    out
}

fn indicator_label(m: IndicatorMode) -> String {
    match m {
        IndicatorMode::Off => tr!("Off", "Нет").to_owned(),
        IndicatorMode::OnSwitch => tr!(
            "For a moment when the layout changes",
            "На миг при смене раскладки"
        )
        .to_owned(),
        IndicatorMode::Always => {
            tr!("Always, following the caret", "Всегда, рядом с курсором").to_owned()
        }
    }
}

/// How the gesture is made, for a sentence: "tap Shift twice".
fn gesture_hint(t: Trigger) -> &'static str {
    match t {
        Trigger::DoubleShift => tr!("tap Shift twice", "дважды нажмите Shift"),
        Trigger::DoubleCtrl => tr!("tap Ctrl twice", "дважды нажмите Ctrl"),
        Trigger::Pause => tr!("press Pause", "нажмите Pause"),
        Trigger::Off => "",
    }
}

fn confidence_label(c: Confidence) -> String {
    match c {
        Confidence::Cautious => tr!(
            "Cautious: only words the language cannot have",
            "Осторожно: только слова, невозможные в языке"
        ),
        Confidence::Normal => tr!("Normal", "Обычно"),
        Confidence::Bold => tr!(
            "Bold: most wrong words, a rare mistake",
            "Смело: почти все, изредка ошибка"
        ),
    }
    .to_owned()
}

fn trigger_label(t: Trigger) -> String {
    match t {
        Trigger::DoubleShift => tr!("Shift, twice", "Shift дважды").to_owned(),
        Trigger::DoubleCtrl => tr!("Ctrl, twice", "Ctrl дважды").to_owned(),
        Trigger::Pause => "Pause/Break".to_owned(),
        Trigger::Off => tr!("None", "Нет").to_owned(),
    }
}

fn mode_label(app: &App, mode: RuleMode) -> String {
    match mode {
        RuleMode::Off => tr!("Do nothing", "Не вмешиваться").to_owned(),
        RuleMode::First => tr!(
            format!("Start in {}", app.code(0)),
            format!("Начинать в {}", app.code(0))
        ),
        RuleMode::Second => tr!(
            format!("Start in {}", app.code(1)),
            format!("Начинать в {}", app.code(1))
        ),
    }
}
