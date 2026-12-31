use crate::i18n::{file_size, T};
use crate::store::{act, store, Store};
use crate::theme::Preset;
use crate::widgets::*;
use gpui_kit::assets::IconName as I;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, Disableable, Icon, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use reftune_player::EQUALIZER_FREQUENCIES;

/// Nama preset sama di kedua bahasa. Nilai dalam dB, dari 31 Hz sampai 16 kHz.
const EQ_PRESETS: [(&str, [f32; 10]); 7] = [
    ("Flat", [0.; 10]),
    ("Bass", [6., 5., 4., 2., 0., 0., 0., 0., 0., 0.]),
    ("Treble", [0., 0., 0., 0., 0., 1., 2., 4., 5., 6.]),
    ("Vocal", [-2., -2., -1., 1., 3., 4., 3., 1., 0., -1.]),
    ("Rock", [4., 3., 2., 0., -1., -1., 1., 2., 3., 4.]),
    ("Pop", [-1., 0., 2., 3., 3., 2., 0., 0., 1., 1.]),
    ("Acoustic", [3., 3., 2., 1., 1., 1., 2., 2., 2., 1.]),
];

const CACHE_SIZES: [u64; 5] = [1, 2, 5, 10, 20];

pub struct SettingsView {
    search: Entity<InputState>,
    bands: Vec<Entity<SliderState>>,
    scroll: ScrollHandle,
    cache_bytes: u64,
    _subscriptions: Vec<Subscription>,
}

impl SettingsView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(T::SettingsHint.s()));
        let store = store(cx);
        let equalizer = store.read(cx).prefs.equalizer;
        let bands: Vec<_> =
            equalizer.iter().map(|gain| cx.new(|_| SliderState::new().min(-12.).max(12.).step(0.5).default_value(*gain))).collect();
        let mut subscriptions = vec![
            cx.subscribe(&search, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
            cx.observe_in(&store, window, |this: &mut Self, store, window, cx| {
                let equalizer = store.read(cx).prefs.equalizer;
                for (band, gain) in this.bands.iter().zip(equalizer) {
                    if band.read(cx).value().end() != gain {
                        band.update(cx, |band, cx| band.set_value(gain, window, cx));
                    }
                }
                this.cache_bytes = store.read(cx).services.cache.size();
                cx.notify();
            }),
        ];
        for (index, band) in bands.iter().enumerate() {
            subscriptions.push(cx.subscribe(band, move |_, _, event: &SliderEvent, cx| {
                act(cx, |store, cx| {
                    let mut gains = store.prefs.equalizer;
                    match event {
                        SliderEvent::Change(value) => {
                            gains[index] = value.end();
                            store.drag_equalizer(gains, cx);
                        }
                        SliderEvent::Release(value) => {
                            gains[index] = value.end();
                            store.set_equalizer(gains, cx);
                        }
                    }
                })
            }));
        }
        let cache_bytes = store.read(cx).services.cache.size();
        Self { search, bands, scroll: ScrollHandle::new(), cache_bytes, _subscriptions: subscriptions }
    }

    fn equalizer(&self, store: &Store, cx: &App) -> AnyElement {
        let theme = cx.theme().clone();
        let (current, on) = (store.prefs.equalizer, store.prefs.equalizer_on);
        let own: Vec<_> = store.prefs.presets.iter().map(|(name, gains)| (name.clone(), *gains)).collect();
        let mine = own.iter().find(|(_, gains)| *gains == current).map(|(name, _)| name.clone());
        let name = mine
            .clone()
            .or_else(|| EQ_PRESETS.iter().find(|(_, gains)| *gains == current).map(|(name, _)| name.to_string()))
            .unwrap_or_else(|| T::PresetCustom.s().into());
        let bands = self.bands.iter().zip(EQUALIZER_FREQUENCIES).zip(current).map(|((band, frequency), gain)| {
            let label = if frequency >= 1_000 { format!("{}k", frequency / 1_000) } else { frequency.to_string() };
            v_flex()
                .flex_1()
                .items_center()
                .gap_1()
                .child(div().text_xs().text_color(theme.muted_foreground).child(format!("{gain:+.1}")))
                .child(
                    // Slider memakai `flex_1`, jadi tingginya hanya utuh di dalam baris.
                    h_flex()
                        .h(px(130.))
                        .child(Slider::new(band).vertical().h_full().disabled(!on).accessibility_label(format!("{frequency} Hz"))),
                )
                .child(div().text_xs().text_color(theme.muted_foreground).child(label))
        });
        v_flex()
            .w_full()
            .gap_3()
            .child(
                h_flex()
                    .gap_2()
                    .child(toggle("equalizer", T::Equalizer, on, Store::set_equalizer_on))
                    .child(
                        Button::new("eq-preset").small().disabled(!on).label(name).dropdown_caret(true).dropdown_menu(move |mut menu, _, _| {
                            let all = EQ_PRESETS.iter().map(|(name, gains)| (name.to_string(), *gains)).chain(own.iter().cloned());
                            for (name, gains) in all {
                                menu = menu.item(
                                    PopupMenuItem::new(name)
                                        .checked(gains == current)
                                        .on_click(move |_, _, cx| act(cx, |s, cx| s.set_equalizer(gains, cx))),
                                );
                            }
                            menu
                        }),
                    )
                    .child(Button::new("eq-save").small().ghost().label(T::PresetSave.s()).on_click(|_, window, cx| {
                        ask_name(T::PresetSave, T::PresetName, "", T::Save, window, cx, |name, cx| act(cx, |s, cx| s.save_preset(name, cx)));
                    }))
                    .when_some(mine, |this, name| {
                        this.child(
                            Button::new("eq-delete")
                                .small()
                                .ghost()
                                .label(T::PresetDelete.s())
                                .on_click(move |_, _, cx| act(cx, |s, cx| s.delete_preset(&name, cx))),
                        )
                    }),
            )
            .child(h_flex().w_full().max_w(px(560.)).children(bands))
            .into_any_element()
    }
}

/// Pilihan yang saling menggantikan, berupa deretan tombol.
fn choices<V: Copy + PartialEq + 'static>(
    id: &'static str,
    options: Vec<(V, SharedString)>,
    current: V,
    pick: fn(&mut Store, V, &mut Context<Store>),
) -> AnyElement {
    h_flex()
        .gap_2()
        .flex_wrap()
        .children(options.into_iter().enumerate().map(|(i, (value, label))| {
            let button = Button::new((id, i)).small().label(label).toggled(value == current);
            if value == current { button.primary() } else { button }.on_click(move |_, _, cx| act(cx, |s, cx| pick(s, value, cx)))
        }))
        .into_any_element()
}

fn toggle(id: &'static str, label: T, on: bool, set: fn(&mut Store, bool, &mut Context<Store>)) -> AnyElement {
    Switch::new(id)
        .checked(on)
        .accessibility_label(label.s())
        .on_click(move |on: &bool, _, cx| {
            let on = *on;
            act(cx, |s, cx| set(s, on, cx))
        })
        .into_any_element()
}

struct Setting {
    title: T,
    help: String,
    control: AnyElement,
    /// Kontrol yang butuh lebar penuh ditaruh di bawah judul.
    below: bool,
}

impl Render for SettingsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let store_entity = store(cx);
        let photo = store_entity.read(cx).account.profile.as_ref().map(|p| p.photo_url.clone());
        let photo = photo.map(|url| avatar(url.as_deref(), px(32.), cx));
        let store = store_entity.read(cx);
        let prefs = &store.prefs;
        let setting = |title: T, help: &str, control: AnyElement| Setting { title, help: help.into(), control, below: false };
        let button = |id: &'static str, label: T| Button::new(id).small().label(label.s());

        let busy = store.account.busy;
        let sign_in = |label: T| button("sign-in", label).primary().disabled(busy.is_some()).on_click(|_, window, cx| ask_sign_in(window, cx));
        let account = match &store.account.profile {
            None => setting(T::YouTubeMusic, T::AccountHelp.s(), sign_in(busy.unwrap_or(T::SignIn)).into_any_element()),
            Some(profile) => {
                let ended = store.session_ended();
                let status = if ended { T::AccountExpired.s().into() } else { T::LastSync.with(store.synced_ago()) };
                let sync = if ended {
                    sign_in(busy.unwrap_or(T::SignInAgain))
                } else {
                    button("sync", busy.unwrap_or(T::Sync)).disabled(busy.is_some()).on_click(|_, _, cx| act(cx, |s, cx| s.sync(cx)))
                };
                let sign_out = button("sign-out", T::SignOut).ghost().disabled(busy.is_some()).on_click(|_, window, cx| ask_sign_out(window, cx));
                let control = h_flex().gap_2().children(photo).child(sync).child(sign_out);
                setting(T::YouTubeMusic, &format!("{} {status}", T::SignedInAs.with(&profile.name)), control.into_any_element())
            }
        };

        let languages = vec![(0u8, T::LanguageSystem.s().into()), (1, "Bahasa Indonesia".into()), (2, "English".into())];
        let language_now = match prefs.language.as_str() {
            "id" => 1,
            "en" => 2,
            _ => 0u8,
        };
        let mut general = vec![setting(
            T::Language,
            T::LanguageHelp.s(),
            choices("language", languages, language_now, |s, choice, cx| s.set_language(["", "id", "en"][choice as usize], cx)),
        )];
        if crate::windows::has_tray(cx) {
            general.push(setting(
                T::CloseToTray,
                T::CloseToTrayHelp.s(),
                toggle("close-to-tray", T::CloseToTray, prefs.close_to_tray, Store::set_close_to_tray),
            ));
        }
        general.push(setting(T::Discord, T::DiscordHelp.s(), toggle("discord", T::Discord, prefs.discord, Store::set_discord)));
        general.push(setting(
            T::Shortcuts,
            "",
            button("shortcuts", T::Shortcuts).on_click(|_, window, cx| crate::shell::show_shortcuts(window, cx)).into_any_element(),
        ));

        let (preset, dark) = (prefs.preset, prefs.dark);
        let colors = h_flex().gap_2().children(Preset::ALL.map(|option| {
            let dot = div().size(px(12.)).rounded(px(6.)).bg(option.swatch()).border_1().border_color(theme.foreground.opacity(0.4));
            Button::new(option.key())
                .small()
                .toggled(option == preset)
                .when(option == preset, |this| this.border_1().border_color(theme.link))
                .accessibility_label(option.label())
                .child(h_flex().gap_2().child(dot).child(option.label()))
                .on_click(move |_, _, cx| act(cx, |s, cx| s.set_theme(option, dark, cx)))
        }));
        let modes = vec![(true, T::Dark.s().into()), (false, T::Light.s().into())];
        let appearance = vec![
            setting(T::ThemeColor, "", colors.into_any_element()),
            setting(T::ThemeMode, "", choices("mode", modes, dark, |s, dark, cx| s.set_theme(s.prefs.preset, dark, cx))),
            setting(
                T::ReduceMotion,
                T::ReduceMotionHelp.s(),
                toggle("reduce-motion", T::ReduceMotion, prefs.reduce_motion, Store::set_reduce_motion),
            ),
        ];

        let playback = vec![
            setting(T::Autoplay, T::AutoplayHelp.s(), toggle("autoplay", T::Autoplay, prefs.autoplay, Store::set_autoplay)),
            setting(T::Normalize, T::NormalizeHelp.s(), toggle("normalize", T::Normalize, prefs.normalize, Store::set_normalize)),
            Setting { title: T::Equalizer, help: T::EqualizerHelp.s().into(), control: self.equalizer(store, cx), below: true },
        ];

        let sizes = CACHE_SIZES.map(|gb| (gb, SharedString::from(format!("{gb} GB")))).to_vec();
        let data = vec![
            setting(
                T::CacheLimit,
                &T::CacheUsed.with(file_size(self.cache_bytes)),
                choices("cache", sizes, prefs.cache_gb, |s, gb, cx| s.set_cache_gb(gb, cx)),
            ),
            setting(
                T::ClearCache,
                T::ClearCacheHelp.s(),
                button("clear-cache", T::Clear).on_click(|_, _, cx| act(cx, |s, cx| s.clear_cache(cx))).into_any_element(),
            ),
            setting(
                T::ClearHistory,
                T::ClearHistoryHelp.s(),
                button("clear-history", T::Clear)
                    .on_click(|_, window, cx| {
                        confirm(T::ClearHistory, T::ClearHistoryAsk.s().into(), T::Clear, window, cx, |cx| {
                            act(cx, |s, cx| s.clear_history(cx))
                        })
                    })
                    .into_any_element(),
            ),
            setting(
                T::ClearRecent,
                "",
                button("clear-recent", T::Clear).on_click(|_, _, cx| act(cx, |s, cx| s.clear_searches(cx))).into_any_element(),
            ),
        ];
        let mut about = vec![
            setting(T::Version, T::AboutText.s(), div().child(env!("CARGO_PKG_VERSION")).into_any_element()),
            setting(T::Data, T::PrivacyText.s(), div().into_any_element()),
        ];
        if store.update.available() {
            let button = match update_button(false, cx) {
                Some(install) => install,
                None => button("check-update", if store.update.busy { T::GettingUpdate } else { T::CheckUpdate })
                    .disabled(store.update.busy)
                    .on_click(|_, _, cx| act(cx, |s, cx| s.check_update(true, cx))),
            };
            let control = h_flex().gap_3().child(button).child(toggle("auto-update", T::Updates, prefs.auto_update, Store::set_auto_update));
            about.insert(1, setting(T::Updates, T::UpdatesHelp.s(), control.into_any_element()));
        }
        if let Some(log) = crate::startup::log_path() {
            let open = button("open-log", T::OpenFolder).on_click(move |_, _, cx| cx.reveal_path(log));
            about.push(setting(T::Log, T::LogHelp.s(), open.into_any_element()));
        }

        let wanted = self.search.read(cx).value().trim().to_lowercase();
        let groups =
            [(T::Account, vec![account]), (T::General, general), (T::Appearance, appearance), (T::Playback, playback), (T::Data, data), (T::About, about)].map(
                |(group, settings)| {
                    let shown: Vec<_> = settings
                        .into_iter()
                        .filter(|s| wanted.is_empty() || [group.s(), s.title.s(), &s.help].iter().any(|t| t.to_lowercase().contains(&wanted)))
                        .collect();
                    (group, shown)
                },
            );
        let nothing = groups.iter().all(|(_, settings)| settings.is_empty());
        let sections = groups.into_iter().filter(|(_, settings)| !settings.is_empty()).map(|(group, settings)| {
            let rows = settings.into_iter().enumerate().map(|(i, Setting { title, help, control, below })| {
                let text = v_flex()
                    .flex_1()
                    .min_w(px(200.))
                    .child(div().font_weight(FontWeight::MEDIUM).child(title.s()))
                    .when(!help.is_empty(), |this| this.child(div().text_sm().text_color(theme.muted_foreground).child(help)));
                let row = if below { v_flex().gap_3() } else { h_flex().flex_wrap().gap_3() };
                row.p_4().when(i > 0, |this| this.border_t_1().border_color(theme.border)).child(text).child(control)
            });
            v_flex()
                .gap_2()
                .child(heading(group.s()))
                .child(v_flex().rounded(theme.radius_lg).bg(crate::theme::glass(cx).card).children(rows.collect::<Vec<_>>()))
        });
        div()
            .relative()
            .size_full()
            .child(
                div().id("settings").size_full().overflow_y_scroll().track_scroll(&self.scroll).child(
                    v_flex()
                        .w_full()
                        .max_w(px(820.))
                        .px_6()
                        .py_5()
                        .gap_6()
                        .child(
                            h_flex()
                                .gap_4()
                                .child(div().flex_1().text_2xl().font_weight(FontWeight::BOLD).child(T::Settings.s()))
                                .child(
                                    div().w(px(240.)).child(
                                        Input::new(&self.search)
                                            .small()
                                            .cleanable(true)
                                            .aria_label(T::SettingsHint.s())
                                            .prefix(Icon::new(I::Search).small().text_color(theme.muted_foreground)),
                                    ),
                                ),
                        )
                        .children(sections.collect::<Vec<_>>())
                        .when(nothing, |this| this.child(div().text_color(theme.muted_foreground).child(T::EmptyFilter.s()))),
                ),
            )
            .vertical_scrollbar(&self.scroll)
    }
}
