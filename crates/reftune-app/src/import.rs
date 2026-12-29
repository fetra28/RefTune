//! Dialog impor playlist Spotify: tautan, pencocokan, lalu tinjauan lagu yang meragukan.
use crate::i18n::{clock, T};
use crate::route::{parse_link, Link};
use crate::store::{act, store};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::progress::Progress;
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, Disableable, Sizable, WindowExt};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use reftune_core::{CoreError, Track};
use reftune_innertube::spotify::{self, SongMatch, SpotifyPlaylist};
use reftune_storage::ImportRepository;
use std::time::Duration;

/// Jeda antar pencarian. Tanpa jeda, YouTube memblokir koneksi (403) setelah sekitar 120 pencarian.
const PAUSE: Duration = Duration::from_secs(3);
const SOURCE: &str = "spotify";
/// Lagu yang meragukan dicari lagi setelah sehari; yang pasti atau dipilih pengguna tidak pernah.
const RECHECK_AFTER: i64 = 24 * 3600;

pub struct Import {
    input: Entity<InputState>,
    id: Option<String>,
    playlist: Option<SpotifyPlaylist>,
    found: Vec<SongMatch>,
    error: Option<String>,
    /// Berhenti sendiri saat dialog ditutup.
    task: Option<Task<()>>,
    focus: FocusHandle,
    _enter: Subscription,
}

impl Import {
    pub fn open(id: Option<String>, window: &mut Window, cx: &mut App) {
        let import = cx.new(|cx| {
            let input = cx.new(|cx| {
                let link = id.as_ref().map(|id| format!("https://open.spotify.com/playlist/{id}"));
                InputState::new(window, cx).placeholder(T::ImportHint.s()).default_value(link.unwrap_or_default())
            });
            let enter = cx.subscribe_in(&input, window, |this: &mut Self, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.submit(window, cx);
                }
            });
            Self { input, id, playlist: None, found: Vec::new(), error: None, task: None, focus: cx.focus_handle(), _enter: enter }
        });
        window.open_dialog(cx, {
            let import = import.clone();
            // Klik di luar dan Enter tidak menutup dialog, supaya hasil pencocokan tidak terbuang.
            move |dialog, _, _| dialog.title(T::ImportSpotify.s()).w(px(600.)).overlay_closable(false).on_ok(|_, _, _| false).child(import.clone())
        });
        import.update(cx, |this, cx| if this.id.is_some() { this.run(window, cx) } else { this.input.update(cx, |input, cx| input.focus(window, cx)) });
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.task.is_some() {
            return;
        }
        match parse_link(&self.input.read(cx).value()) {
            Some(Link::Spotify(id)) => {
                self.id = Some(id);
                self.run(window, cx);
            }
            _ => {
                self.error = Some(T::ImportNotLink.s().into());
                cx.notify();
            }
        }
    }

    /// Melanjutkan dari lagu terakhir yang sudah dicek, jadi juga dipakai untuk mencoba lagi.
    fn run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.id.clone() else { return };
        self.error = None;
        self.focus.focus(window, cx);
        let services = store(cx).read(cx).services.clone();
        let (playlist, mut done) = (self.playlist.clone(), self.found.len());
        self.task = Some(cx.spawn(async move |this, cx| {
            let result: reftune_core::Result<()> = async {
                let playlist = match playlist {
                    Some(playlist) => playlist,
                    None => {
                        let playlist = joined(tokio::spawn(async move { spotify::playlist(&id).await }).await)?;
                        let _ = this.update(cx, |this, cx| {
                            this.playlist = Some(playlist.clone());
                            cx.notify();
                        });
                        playlist
                    }
                };
                let known = ImportRepository::new(&services.db);
                let mut searched = false;
                while let Some(track) = playlist.tracks.get(done).cloned() {
                    let saved = known.get::<SongMatch>(SOURCE, &track.id).filter(|(found, age)| found.sure || *age < RECHECK_AFTER);
                    let found = match saved {
                        Some((found, _)) => found,
                        None => {
                            if std::mem::replace(&mut searched, true) {
                                cx.background_executor().timer(PAUSE).await;
                            }
                            let (api, id) = (services.api.clone(), track.id.clone());
                            let search = tokio::spawn(async move { api.search_songs(&track.query()).await.map(|songs| track.rank(songs)) });
                            let found = joined(search.await)?;
                            known.put(SOURCE, &id, &found)?;
                            found
                        }
                    };
                    done += 1;
                    let _ = this.update(cx, |this, cx| {
                        this.found.push(found);
                        cx.notify();
                    });
                }
                Ok(())
            }
            .await;
            let _ = this.update(cx, |this, cx| {
                this.task = None;
                this.error = result.err().map(|e| match e {
                    CoreError::NotFound(_) => T::ImportNotFound.s().into(),
                    CoreError::Api { status: 403 | 429, .. } if this.playlist.is_some() => T::ImportBusy.s().into(),
                    e => e.to_string(),
                });
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn chosen(&self) -> Vec<Track> {
        self.found.iter().filter_map(|m| m.options.get(m.pick?).cloned()).collect()
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(playlist) = &self.playlist else { return };
        let (name, tracks) = (playlist.name.clone(), self.chosen());
        // Pilihan pengguna dipakai lagi saat impor ulang; yang dilewati tetap ditanyakan.
        let known = ImportRepository::new(&store(cx).read(cx).services.db);
        for (track, found) in playlist.tracks.iter().zip(&self.found).filter(|(_, found)| !found.sure) {
            if let Err(e) = known.put(SOURCE, &track.id, &SongMatch { sure: found.pick.is_some(), ..found.clone() }) {
                tracing::warn!("Pilihan impor tidak tersimpan: {e}");
            }
        }
        window.close_dialog(cx);
        act(cx, |s, cx| s.create_playlist(&name, &tracks, cx));
    }

    fn doubtful_row(&self, index: usize, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let (wanted, found) = (&self.playlist.as_ref().expect("lagu dicocokkan setelah playlist dimuat").tracks[index], &self.found[index]);
        let describe = |t: &Track| format!("{} · {} · {}", t.title, t.artist_name, clock(t.duration_ms));
        let label = found.pick.and_then(|i| found.options.get(i)).map_or(T::ImportSkip.s().into(), describe);
        let names: Vec<String> = found.options.iter().map(describe).collect();
        let (pick, this) = (found.pick, cx.entity().downgrade());
        let choice = Button::new(("import-pick", index))
            .outline()
            .small()
            .w_full()
            .justify_between()
            .dropdown_caret(true)
            .accessibility_label(format!("{}: {label}", wanted.title))
            .child(div().min_w_0().truncate().child(label))
            .dropdown_menu(move |menu, _, _| {
                let options = names.iter().cloned().enumerate().map(|(i, name)| (Some(i), name));
                options.chain([(None, T::ImportSkip.s().into())]).fold(menu.max_w(px(520.)), |menu, (value, name)| {
                    let this = this.clone();
                    menu.item(PopupMenuItem::new(name).checked(value == pick).on_click(move |_, _, cx| {
                        let _ = this.update(cx, |this, cx| {
                            this.found[index].pick = value;
                            cx.notify();
                        });
                    }))
                })
            });
        v_flex()
            .py_2()
            .gap_1()
            .child(
                h_flex()
                    .gap_2()
                    .child(div().min_w_0().truncate().font_weight(FontWeight::MEDIUM).child(wanted.title.clone()))
                    .child(div().flex_1().min_w_0().truncate().text_sm().text_color(muted).child(format!("{} · {}", wanted.artists, clock(wanted.duration_ms)))),
            )
            .child(choice)
    }
}

fn joined<R>(result: Result<reftune_core::Result<R>, tokio::task::JoinError>) -> reftune_core::Result<R> {
    result.unwrap_or_else(|e| Err(CoreError::InvalidState(e.to_string())))
}

impl Render for Import {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let busy = self.task.is_some();
        let note = |text: String| div().text_sm().text_color(theme.muted_foreground).child(text);
        let total = self.playlist.as_ref().map_or(0, |p| p.tracks.len());
        let complete = total > 0 && self.found.len() == total;
        let body = v_flex().gap_3().track_focus(&self.focus).map(|this| match &self.playlist {
            None => this.child(note(T::ImportHelp.s().into())).child(Input::new(&self.input).disabled(busy).aria_label(T::ImportHint.s())),
            Some(playlist) => this
                .child(div().font_weight(FontWeight::MEDIUM).child(playlist.name.clone()))
                .when(total >= spotify::MAX_TRACKS, |this| this.child(note(T::ImportLimit.s().into())))
                .when(!complete, |this| {
                    let checked = T::ImportMatched.with(format!("{} / {total}", self.found.len()));
                    this.child(note(checked.clone()))
                        .child(Progress::new("import-progress").value(self.found.len() as f32 / total as f32 * 100.).accessibility_label(checked))
                })
                .when(complete, |this| {
                    let doubtful: Vec<usize> = (0..total).filter(|i| !self.found[*i].sure).collect();
                    let this = this.child(note(T::ImportSure.with(total - doubtful.len())));
                    if doubtful.is_empty() {
                        return this;
                    }
                    let rows: Vec<_> = doubtful.iter().map(|i| self.doubtful_row(*i, cx).into_any_element()).collect();
                    this.child(note(T::ImportDoubtful.with(rows.len())))
                        .child(v_flex().id("import-review").max_h(px(300.)).overflow_y_scroll().pr_2().children(rows))
                }),
        });
        let count = self.chosen().len();
        let ok = Button::new("import-ok").primary().map(|this| {
            if complete {
                this.label(T::ImportSave.with(count)).disabled(count == 0).on_click(cx.listener(|this, _, window, cx| this.save(window, cx)))
            } else if self.playlist.is_some() && !busy {
                this.label(T::Retry.s()).on_click(cx.listener(|this, _, window, cx| this.run(window, cx)))
            } else {
                this.label(T::ImportFind.s()).loading(busy).on_click(cx.listener(|this, _, window, cx| this.submit(window, cx)))
            }
        });
        body.children(self.error.clone().map(|error| div().text_sm().text_color(theme.danger).child(error))).child(
            h_flex()
                .gap_2()
                .justify_end()
                .child(Button::new("import-cancel").ghost().label(T::Cancel.s()).on_click(|_, window, cx| window.close_dialog(cx)))
                .child(ok),
        )
    }
}
