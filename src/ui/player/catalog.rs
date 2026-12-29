use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, TryRecvError},
};

use eframe::egui::{self, Align2, Id, Rect, RichText, Sense, Stroke, TextureHandle, Ui, pos2, vec2};

use super::{Layout, Player, entered_path, horizontal_line, panel, time_label};
use crate::{
    library::{Command, Track, title_from_path},
    ui::{
        player::{
            queue_edit::Edit,
            widgets::{self, Icon, button, label, trim},
        },
        theme::{Palette, label_font},
    },
};

fn row_height() -> f32 {
    (36.0 * crate::ui::theme::font_scale()).round().max(30.0)
}
pub(in crate::ui::player) const UNKNOWN_ARTIST: &str = "Неизвестный артист";
pub(in crate::ui::player) const UNKNOWN_ALBUM: &str = "Без альбома";

#[derive(Clone, Default, PartialEq, Eq)]
pub(in crate::ui::player) enum Page {
    #[default]
    Home,
    All,
    Artists,
    Albums,
    Artist(String),
    Album(String, Option<String>),
    Playlists,
    Playlist(i64),
    Favorites,
    Recent(bool),
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Sort {
    #[default]
    Order,
    Title,
    Artist,
    Album,
    Year,
    Time,
    Format,
}

#[derive(Default)]
pub(in crate::ui::player) struct CatalogUi {
    page: Page,
    rows: Vec<PathBuf>,
    groups: Vec<(String, usize)>,
    cached: Option<(u64, usize, String, Page, Sort, bool)>,
    chosen: BTreeSet<usize>,
    anchor: Option<usize>,
    sort: Sort,
    descending: bool,
    dialog: Option<Dialog>,
}

#[derive(Default)]
pub(in crate::ui::player) struct EmbeddedCover {
    pub(super) requested: Option<PathBuf>,
    pub(super) pending: Option<crate::library::covers::RgbaImage>,
    pub(super) texture: Option<TextureHandle>,
    pub(super) source: Option<crate::library::covers::RgbaImage>,
    pub(super) appearance: Option<(crate::persist::CoverStyle, usize)>,
    pub(in crate::ui::player) color: Option<[u8; 3]>,
}

enum Dialog {
    Info(PathBuf),
    Folder(FolderPicker),
    Name {
        name: String,
        id: Option<i64>,
        paths: Vec<PathBuf>,
    },
    Delete(i64, String),
}

type FolderListing = (Vec<PathBuf>, Vec<PathBuf>);

struct FolderPicker {
    path: PathBuf,
    input: String,
    entries: Vec<PathBuf>,
    drives: Vec<PathBuf>,
    pending: Option<Receiver<std::io::Result<FolderListing>>>,
    error: Option<String>,
}

impl FolderPicker {
    fn open(path: PathBuf) -> Self {
        let (tx, rx) = mpsc::channel();
        let directory = path.clone();
        std::thread::spawn(move || {
            let list = || -> std::io::Result<(Vec<PathBuf>, Vec<PathBuf>)> {
                let mut entries = Vec::new();
                for entry in std::fs::read_dir(directory)? {
                    let entry = entry?;
                    if entry.file_type()?.is_dir() {
                        entries.push(entry.path());
                    }
                }
                entries.sort_unstable();
                #[cfg(windows)]
                let drives = (b'A'..=b'Z')
                    .map(|letter| PathBuf::from(format!("{}:\\", letter as char)))
                    .filter(|drive| drive.exists())
                    .collect();
                #[cfg(not(windows))]
                let drives = Vec::new();
                Ok((entries, drives))
            };
            let _ = tx.send(list());
        });
        Self {
            input: path.display().to_string(),
            path,
            entries: Vec::new(),
            drives: Vec::new(),
            pending: Some(rx),
            error: None,
        }
    }

    fn poll(&mut self, ctx: &egui::Context) {
        let Some(pending) = &self.pending else {
            return;
        };
        match pending.try_recv() {
            Ok(Ok((entries, drives))) => {
                self.entries = entries;
                self.drives = drives;
            }
            Ok(Err(error)) => self.error = Some(error.to_string()),
            Err(TryRecvError::Disconnected) => self.error = Some("Папка недоступна".into()),
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(std::time::Duration::from_millis(35));
                return;
            }
        }
        self.pending = None;
    }
}

impl Layout {
    pub(in crate::ui::player) fn receive_cover(
        &mut self,
        path: PathBuf,
        image: Option<crate::library::covers::RgbaImage>,
    ) {
        if self.embedded_cover.requested.as_ref() == Some(&path) {
            self.embedded_cover.pending = image;
        }
    }
}

impl CatalogUi {
    pub(in crate::ui::player) fn is_home(&self) -> bool {
        self.page == Page::Home
    }

    pub(in crate::ui::player) fn page_tag(&self) -> u8 {
        match self.page {
            Page::Home => 0,
            Page::All => 1,
            Page::Artists => 2,
            Page::Albums => 3,
            Page::Artist(_) => 4,
            Page::Album(..) => 5,
            Page::Playlists => 6,
            Page::Playlist(_) => 7,
            Page::Favorites => 8,
            Page::Recent(false) => 9,
            Page::Recent(true) => 10,
        }
    }

    pub(super) fn has_dialog(&self) -> bool {
        self.dialog.is_some()
    }

    pub(super) fn selected_index(&self) -> Option<usize> {
        self.anchor
            .filter(|at| self.chosen.contains(at))
            .or_else(|| self.chosen.first().copied())
            .filter(|&index| index < self.rows.len())
    }

    fn select(&mut self, index: usize, modifiers: egui::Modifiers) {
        if modifiers.shift {
            let anchor = self.anchor.unwrap_or(index);
            self.chosen.clear();
            self.chosen.extend(anchor.min(index)..=anchor.max(index));
            self.anchor = Some(anchor);
        } else if modifiers.command || modifiers.ctrl {
            if !self.chosen.insert(index) {
                self.chosen.remove(&index);
            }
            self.anchor = Some(index);
        } else {
            self.chosen.clear();
            self.chosen.insert(index);
            self.anchor = Some(index);
        }
    }
}

fn playback_rows(
    rows: &[PathBuf],
    selected: usize,
    missing: impl Fn(&Path) -> bool,
) -> Option<(Vec<PathBuf>, usize)> {
    if missing(rows.get(selected)?) {
        return None;
    }
    let mut queue = Vec::with_capacity(rows.len());
    let mut track = 0;
    for (index, path) in rows.iter().enumerate() {
        if index == selected {
            track = queue.len();
        }
        if !missing(path) {
            queue.push(path.clone());
        }
    }
    Some((queue, track))
}

pub(in crate::ui::player) fn artist(track: &Track) -> &str {
    track
        .artist
        .as_deref()
        .filter(|text| !text.is_empty())
        .unwrap_or(UNKNOWN_ARTIST)
}

pub(in crate::ui::player) fn album(track: &Track) -> &str {
    track
        .album
        .as_deref()
        .filter(|text| !text.is_empty())
        .unwrap_or(UNKNOWN_ALBUM)
}

pub(in crate::ui::player) fn track_count(n: usize) -> String {
    let word = if (11..=14).contains(&(n % 100)) {
        "треков"
    } else {
        match n % 10 {
            1 => "трек",
            2..=4 => "трека",
            _ => "треков",
        }
    };
    format!("{n} {word}")
}

pub(in crate::ui::player) fn format_label(path: &Path, meta: Option<&Track>) -> String {
    let format = path
        .extension()
        .and_then(|text| text.to_str())
        .unwrap_or("—")
        .to_uppercase();
    meta.and_then(|track| track.bitrate)
        .map_or_else(|| format.clone(), |bitrate| format!("{format} · {bitrate}"))
}

impl Player {
    pub(in crate::ui::player) fn open_catalog(&mut self, page: Page) {
        let view = &mut self.layout.catalog;
        if view.page != page {
            view.page = page;
            view.sort = Sort::Order;
            view.descending = false;
        }
        self.layout.settings = false;
        self.layout.now = false;
        self.layout.side = false;
    }

    pub(super) fn catalog_back(&mut self) -> bool {
        let parent = match &self.layout.catalog.page {
            Page::Artist(_) => Page::Artists,
            Page::Album(_, Some(name)) => Page::Artist(name.clone()),
            Page::Album(_, None) => Page::Albums,
            Page::Playlist(_) => Page::Playlists,
            _ => return false,
        };
        self.open_catalog(parent);
        true
    }

    pub(in crate::ui::player) fn pick_folder(&mut self) {
        let start = dirs::audio_dir()
            .filter(|path| path.is_dir())
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("."));
        self.layout.catalog.dialog = Some(Dialog::Folder(FolderPicker::open(start)));
    }

    pub(in crate::ui::player) fn current_cover(&self) -> Option<widgets::CoverArt> {
        self.current_cover_handle()
            .map(|(texture, snap_60)| widgets::CoverArt {
                texture: texture.id(),
                snap_60,
            })
    }

    pub(in crate::ui::player) fn current_cover_handle(&self) -> Option<(&TextureHandle, bool)> {
        let embedded = &self.layout.embedded_cover;
        if self.state.queue.get(self.state.track) == embedded.requested.as_ref()
            && let Some(texture) = &embedded.texture
        {
            return Some((texture, false));
        }
        self.layout
            .cover_texture
            .as_ref()
            .map(|(_, _, texture)| (texture, true))
    }

    pub(super) fn toggle_favorite(&mut self, path: PathBuf) {
        let favorite = !self.catalog.favorites.contains(&path);
        self.set_favorite(vec![path], favorite);
    }

    fn set_favorite(&mut self, paths: Vec<PathBuf>, favorite: bool) {
        for path in paths {
            if self.library_command(Command::SetFavorite(path.clone(), favorite)) {
                if favorite {
                    self.catalog.favorites.insert(path);
                } else {
                    self.catalog.favorites.remove(&path);
                }
            }
        }
        self.catalog_version = self.catalog_version.wrapping_add(1);
        self.notify(
            if favorite {
                "ИЗБРАННОЕ · ДОБАВЛЕНО"
            } else {
                "ИЗБРАННОЕ · УБРАНО"
            }
            .into(),
        );
    }

    pub(super) fn catalog_nav(&mut self, ui: &mut Ui, p: Palette, title: &str, page: Page) {
        let active = !self.layout.settings
            && !self.layout.now
            && match (&page, &self.layout.catalog.page) {
                (Page::Artists, Page::Artist(_) | Page::Album(_, Some(_)))
                | (Page::Albums, Page::Album(_, None))
                | (Page::Playlists, Page::Playlist(_))
                | (Page::Recent(_), Page::Recent(_)) => true,
                (page, current) => page == current,
            };
        if list_line(ui, p, title, "", active) {
            self.open_catalog(page);
        }
    }

    fn refresh_catalog(&mut self) {
        let view = &mut self.layout.catalog;
        let key = (
            self.catalog_version,
            self.state.queue.len(),
            self.layout.search.clone(),
            view.page.clone(),
            view.sort,
            view.descending,
        );
        if view.cached.as_ref() == Some(&key) {
            return;
        }
        let mut selected = std::collections::HashMap::<_, usize>::new();
        for path in view.chosen.iter().filter_map(|&i| view.rows.get(i)) {
            *selected.entry(path.clone()).or_default() += 1;
        }
        let anchor = view.anchor.and_then(|i| view.rows.get(i).cloned());
        let same_view = view.cached.as_ref().is_some_and(|old| old.3 == key.3);
        view.rows.clear();
        view.groups.clear();
        let search = self.catalog.search(&self.layout.search);
        let filtered: std::collections::HashSet<_> = search
            .iter()
            .map(|&index| self.catalog.tracks[index].path.as_path())
            .collect();
        let path_matches = |path: &Path| {
            filtered.contains(path)
                || (self.catalog.track(path).is_none()
                    && self.layout.search.split_whitespace().all(|part| {
                        title_from_path(path)
                            .to_lowercase()
                            .contains(&part.to_lowercase())
                    }))
        };
        let mut groups = BTreeMap::<String, usize>::new();
        match &view.page {
            Page::Artists | Page::Albums | Page::Artist(_) => {
                for index in search {
                    let track = &self.catalog.tracks[index];
                    let group = match &view.page {
                        Page::Artists => artist(track),
                        Page::Artist(name) if name != artist(track) => continue,
                        _ => album(track),
                    };
                    *groups.entry(group.into()).or_default() += 1;
                }
                view.groups = groups.into_iter().collect();
            }
            Page::Home | Page::Playlists => {}
            Page::Playlist(id) => {
                if let Some(playlist) = self
                    .catalog
                    .playlists
                    .iter()
                    .find(|playlist| playlist.id == *id)
                {
                    view.rows.extend(
                        playlist
                            .tracks
                            .iter()
                            .filter(|path| path_matches(path))
                            .cloned(),
                    );
                }
            }
            Page::Recent(added) => {
                let source = if *added {
                    &self.catalog.added
                } else {
                    &self.catalog.recent
                };
                view.rows
                    .extend(source.iter().filter(|path| path_matches(path)).cloned());
            }
            Page::Favorites => {
                view.rows.extend(
                    self.catalog
                        .favorites
                        .iter()
                        .filter(|path| path_matches(path))
                        .cloned(),
                );
            }
            Page::Album(name, owner) => {
                view.rows.extend(search.into_iter().filter_map(|index| {
                    let track = &self.catalog.tracks[index];
                    (album(track) == name
                        && owner.as_deref().is_none_or(|owner| artist(track) == owner))
                    .then(|| track.path.clone())
                }));
            }
            Page::All => {
                view.rows.extend(
                    search
                        .into_iter()
                        .map(|index| self.catalog.tracks[index].path.clone()),
                );
                let mut extra = std::collections::HashSet::new();
                view.rows.extend(
                    self.state
                        .queue
                        .iter()
                        .filter(|path| {
                            self.catalog.track(path).is_none()
                                && extra.insert(*path)
                                && path_matches(path)
                        })
                        .cloned(),
                );
            }
        }
        let ordered_list = matches!(view.page, Page::Playlist(_) | Page::Recent(_));
        let meta = |path: &Path| self.catalog.track(path);
        match view.sort {
            Sort::Order if ordered_list => {}
            Sort::Order => view.rows.sort_by_cached_key(|path| {
                let track = meta(path);
                (
                    track.map_or("", artist).to_lowercase(),
                    track.map_or("", album).to_lowercase(),
                    track.and_then(|track| track.number).unwrap_or(u32::MAX),
                    track.map_or_else(
                        || title_from_path(path).to_lowercase(),
                        |track| track.title.to_lowercase(),
                    ),
                )
            }),
            Sort::Title => view.rows.sort_by_cached_key(|path| {
                self.catalog.track(path).map_or_else(
                    || title_from_path(path).to_lowercase(),
                    |track| track.title.to_lowercase(),
                )
            }),
            Sort::Artist => view
                .rows
                .sort_by_cached_key(|path| meta(path).map_or("", artist).to_lowercase()),
            Sort::Album => view
                .rows
                .sort_by_cached_key(|path| meta(path).map_or("", album).to_lowercase()),
            Sort::Year => view
                .rows
                .sort_by_key(|path| meta(path).and_then(|track| track.year)),
            Sort::Time => view.rows.sort_by(|a, b| {
                meta(a)
                    .and_then(|track| track.duration)
                    .unwrap_or_default()
                    .total_cmp(&meta(b).and_then(|track| track.duration).unwrap_or_default())
            }),
            Sort::Format => view
                .rows
                .sort_by_cached_key(|path| format_label(path, meta(path))),
        }
        if view.descending {
            view.rows.reverse();
        }
        if !same_view {
            view.chosen.clear();
            view.anchor = None;
        } else if view.chosen.iter().any(|&i| view.rows.get(i).is_none()) || !selected.is_empty() {
            view.chosen.clear();
            view.anchor = view
                .rows
                .iter()
                .position(|path| Some(path) == anchor.as_ref());
            for (index, path) in view.rows.iter().enumerate() {
                if let Some(count) = selected.get_mut(path) {
                    view.chosen.insert(index);
                    *count -= 1;
                    if *count == 0 {
                        selected.remove(path);
                    }
                    if selected.is_empty() {
                        break;
                    }
                }
            }
        }
        view.cached = Some(key);
    }

    pub(super) fn library(&mut self, ui: &mut Ui, p: Palette) {
        self.refresh_catalog();
        let page = self.layout.catalog.page.clone();
        if page == Page::Home {
            self.home_page(ui, p);
            return;
        }
        let detail = matches!(page, Page::Artist(_) | Page::Album(..) | Page::Playlist(_));
        let title = match &page {
            Page::Home => "ГЛАВНАЯ",
            Page::All => "ВСЕ ТРЕКИ",
            Page::Artists => "АРТИСТЫ",
            Page::Albums => "АЛЬБОМЫ",
            Page::Artist(name) | Page::Album(name, _) => name,
            Page::Playlists => "ПЛЕЙЛИСТЫ",
            Page::Playlist(id) => self
                .catalog
                .playlists
                .iter()
                .find(|playlist| playlist.id == *id)
                .map_or("ПЛЕЙЛИСТ", |playlist| playlist.name.as_str()),
            Page::Favorites => "ИЗБРАННОЕ",
            Page::Recent(_) => "НЕДАВНИЕ",
        }
        .to_owned();
        ui.horizontal_wrapped(|ui| {
            if detail && button(ui, p, "НАЗАД", false).clicked() {
                self.catalog_back();
                return;
            }
            ui.label(RichText::new(title).font(label_font(18.0)).color(p.hi));
            let view = &self.layout.catalog;
            let count = match page {
                Page::Artist(_) => Some(view.groups.iter().map(|(_, count)| count).sum()),
                Page::Album(..)
                | Page::Playlist(_)
                | Page::All
                | Page::Favorites
                | Page::Recent(_) => Some(view.rows.len()),
                _ => None,
            };
            if let Some(count) = count {
                label(ui, p, track_count(count), 11.0);
            }
            if matches!(page, Page::All) && button(ui, p, "+ МУЗЫКА", false).clicked() {
                self.pick_folder();
            }
            if let Page::Artist(name) = &page
                && button(ui, p, "ВОЛНА ПО АРТИСТУ", false).clicked()
            {
                self.start_wave(crate::ui::player::wave::WaveAnchor::Artist(name.clone()));
            }
        });
        ui.add_space(10.0);
        match page {
            Page::Artists | Page::Albums | Page::Artist(_) => self.group_list(ui, p, &page),
            Page::Playlists => self.playlists(ui, p),
            Page::Playlist(id) => {
                self.playlist_actions(ui, p, id);
                self.track_table(ui, p);
            }
            Page::Recent(added) => {
                ui.horizontal(|ui| {
                    if button(ui, p, "ПРОИГРАННЫЕ", !added).clicked() {
                        self.open_catalog(Page::Recent(false));
                    }
                    if button(ui, p, "ДОБАВЛЕННЫЕ", added).clicked() {
                        self.open_catalog(Page::Recent(true));
                    }
                });
                self.track_table(ui, p);
            }
            Page::All if self.catalog.tracks.is_empty() && self.state.queue.is_empty() => {
                ui.add_space((ui.available_height() * 0.28).max(0.0));
                ui.vertical_centered(|ui| {
                    ui.label(
                        RichText::new("ЭФИР ПУСТ — добавь музыку")
                            .font(label_font(18.0))
                            .color(p.hi),
                    );
                    if button(ui, p, "ВЫБРАТЬ ПАПКУ С МУЗЫКОЙ", false).clicked()
                    {
                        self.pick_folder();
                    }
                    label(ui, p, "или перетащи файлы", 12.0);
                });
            }
            _ => self.track_table(ui, p),
        }
    }

    fn group_list(&mut self, ui: &mut Ui, p: Palette, page: &Page) {
        let groups = &self.layout.catalog.groups;
        let mut open = None;
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::vertical()
            .id_salt("group-list")
            .show_rows(ui, row_height(), groups.len(), |ui, rows| {
                for index in rows {
                    let (name, count) = &groups[index];
                    if list_line(ui, p, name, &format!("{}  ›", track_count(*count)), false) {
                        open = Some(match page {
                            Page::Artists => Page::Artist(name.clone()),
                            Page::Artist(owner) => Page::Album(name.clone(), Some(owner.clone())),
                            _ => Page::Album(name.clone(), None),
                        });
                    }
                }
            });
        if groups.is_empty() {
            label(ui, p, "Нет совпадений", 12.0);
        }
        if let Some(page) = open {
            self.open_catalog(page);
        }
    }

    fn playlists(&mut self, ui: &mut Ui, p: Palette) {
        ui.horizontal_wrapped(|ui| {
            if button(ui, p, "+ ПЛЕЙЛИСТ", false).clicked() {
                self.name_playlist(Vec::new());
            }
            if ui
                .add_enabled_ui(!self.state.queue.is_empty(), |ui| {
                    button(ui, p, "+ СОХРАНИТЬ ОЧЕРЕДЬ", false)
                })
                .inner
                .clicked()
            {
                self.name_playlist(self.queue_paths());
            }
            if button(ui, p, "ИМПОРТ / ЭКСПОРТ", false).clicked() {
                self.import_hint();
            }
        });
        let mut open = None;
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::vertical().id_salt("playlists").show_rows(
            ui,
            row_height(),
            self.catalog.playlists.len(),
            |ui, rows| {
                for index in rows {
                    let playlist = &self.catalog.playlists[index];
                    if list_line(
                        ui,
                        p,
                        &playlist.name,
                        &format!("{}  ›", track_count(playlist.tracks.len())),
                        false,
                    ) {
                        open = Some(playlist.id);
                    }
                }
            },
        );
        if let Some(id) = open {
            self.open_catalog(Page::Playlist(id));
        }
    }

    fn playlist_actions(&mut self, ui: &mut Ui, p: Palette, id: i64) {
        let Some(playlist) = self.catalog.playlists.iter().find(|entry| entry.id == id) else {
            return;
        };
        ui.horizontal_wrapped(|ui| {
            if button(ui, p, "ПЕРЕИМЕНОВАТЬ", false).clicked() {
                self.layout.catalog.dialog = Some(Dialog::Name {
                    name: playlist.name.clone(),
                    id: Some(id),
                    paths: Vec::new(),
                });
            }
            if button(ui, p, "УДАЛИТЬ", false).clicked() {
                self.layout.catalog.dialog = Some(Dialog::Delete(id, playlist.name.clone()));
            }
        });
        let mut export = None;
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.layout.playlist_input)
                    .id(Id::unique("playlist-export-path"))
                    .desired_width(230.0)
                    .hint_text("Путь к M3U или M3U8"),
            );
            let path = entered_path(&self.layout.playlist_input)
                .filter(|path| crate::library::is_playlist(path));
            if let Some(path) = path
                && button(ui, p, "ЭКСПОРТ", false).clicked()
            {
                export = Some((path, playlist.tracks.clone()));
            }
        });
        if let Some((path, tracks)) = export {
            self.library_command(Command::ExportPlaylist(path, tracks));
        }
    }

    pub(in crate::ui::player) fn open_new_playlist_dialog(&mut self) {
        self.name_playlist(Vec::new());
    }

    fn name_playlist(&mut self, paths: Vec<PathBuf>) {
        self.layout.catalog.dialog = Some(Dialog::Name {
            name: String::new(),
            id: None,
            paths,
        });
    }
}

fn list_line(ui: &mut Ui, p: Palette, name: &str, details: &str, selected: bool) -> bool {
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), row_height()), Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
    let t = crate::ui::player::anim::toggle(
        ui.ctx(),
        response.id.with("row-anim"),
        selected || response.hovered(),
        crate::ui::player::anim::FAST,
        crate::ui::player::anim::enabled(ui.ctx()),
    );
    if t > 0.01 {
        ui.painter()
            .rect_filled(rect, 0.0, p.pan.lerp_to_gamma(p.acc, 0.19 * t));
        if selected {
            ui.painter().rect_filled(
                Rect::from_min_size(rect.min, vec2(2.0, rect.height())),
                0.0,
                p.acc.gamma_multiply(t),
            );
        }
    }
    let font = label_font(12.0);
    let detail_width = if details.is_empty() { 0.0 } else { 115.0 };
    let name_rect = Rect::from_min_max(
        rect.min + vec2(8.0, 0.0),
        rect.max - vec2(detail_width, 0.0),
    );
    trim(ui.painter(), name_rect, name, font.clone(), p.hi);
    if detail_width != 0.0 {
        ui.painter().text(
            rect.right_center() - vec2(9.0, 0.0),
            Align2::RIGHT_CENTER,
            details,
            font,
            p.dim,
        );
    }
    ui.painter()
        .hline(rect.x_range(), rect.bottom(), Stroke::new(1.0, p.line));
    response.clicked()
}

#[derive(Clone, Copy)]
enum Cell {
    Sort(Sort, &'static str),
    Favorite,
    Info,
}

fn table_cells(width: f32) -> Vec<(Cell, f32)> {
    let fs = crate::ui::theme::font_scale().max(1.0);
    let num_w = (34.0 * fs).round();
    let fav_w = (28.0 * fs).round();
    let artist_w = (108.0 * fs).round();
    let album_w = (122.0 * fs).round();
    let year_w = (49.0 * fs).round();
    let time_w = (64.0 * fs).round();
    let format_w = (88.0 * fs).round();
    let info_w = (32.0 * fs).round();
    let mut cells = vec![(Cell::Sort(Sort::Order, "№"), num_w), (Cell::Favorite, fav_w)];
    let artist = width >= 370.0;
    let album = width >= 550.0;
    let year = width >= 675.0;
    let format = width >= 810.0;
    let fixed = (num_w + fav_w + time_w + info_w)
        + artist_w * f32::from(artist)
        + album_w * f32::from(album)
        + year_w * f32::from(year)
        + format_w * f32::from(format);
    cells.push((
        Cell::Sort(Sort::Title, "НАЗВАНИЕ"),
        (width - fixed).max(34.0),
    ));
    if artist {
        cells.push((Cell::Sort(Sort::Artist, "АРТИСТ"), artist_w));
    }
    if album {
        cells.push((Cell::Sort(Sort::Album, "АЛЬБОМ"), album_w));
    }
    if year {
        cells.push((Cell::Sort(Sort::Year, "ГОД"), year_w));
    }
    cells.push((Cell::Sort(Sort::Time, "ВРЕМЯ"), time_w));
    if format {
        cells.push((Cell::Sort(Sort::Format, "ФОРМАТ"), format_w));
    }
    cells.push((Cell::Info, info_w));
    cells
}

fn cell_rects(rect: Rect, cells: &[(Cell, f32)]) -> impl Iterator<Item = (Cell, Rect)> {
    let mut left = rect.left();
    cells.iter().map(move |&(cell, width)| {
        let rect = Rect::from_min_size(pos2(left, rect.top()), vec2(width, rect.height()));
        left += width;
        (cell, rect)
    })
}

fn cell_button(
    ui: &Ui,
    p: Palette,
    rect: Rect,
    id: Id,
    text: &str,
    tooltip: &str,
    color: egui::Color32,
) -> egui::Response {
    let response = ui.interact(rect.shrink(2.0), id, Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tooltip));
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        text,
        label_font(13.0),
        if response.hovered() { p.hi } else { color },
    );
    response.on_hover_text(tooltip)
}

impl Player {
    fn track_table(&mut self, ui: &mut Ui, p: Palette) {
        let cells = table_cells(ui.available_width());
        let (header, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
        for (index, (cell, rect)) in cell_rects(header, &cells).enumerate() {
            let (text, response, active) = match cell {
                Cell::Sort(sort, title) => {
                    let response =
                        ui.interact(rect, ui.scope_id().with(("sort", index)), Sense::click());
                    let view = &mut self.layout.catalog;
                    if response.clicked() {
                        view.descending = view.sort == sort && !view.descending;
                        view.sort = sort;
                    }
                    let active = view.sort == sort;
                    let mark = if active && view.descending {
                        " −"
                    } else if active {
                        " +"
                    } else {
                        ""
                    };
                    (format!("{title}{mark}"), Some(response), active)
                }
                Cell::Favorite => ("♥".into(), None, false),
                Cell::Info => ("i".into(), None, false),
            };
            let color = if active || response.is_some_and(|response| response.hovered()) {
                p.hi
            } else {
                p.dim
            };
            trim(
                ui.painter(),
                rect.shrink2(vec2(5.0, 0.0)),
                &text,
                label_font(10.0),
                color,
            );
        }
        horizontal_line(ui, header.bottom(), p);
        let height = (ui.available_height() - 25.0).max(0.0);
        let count = self.layout.catalog.rows.len();
        if count == 0 {
            label(ui, p, "Нет треков", 12.0);
        }
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            egui::ScrollArea::vertical()
                .id_salt("catalog-table")
                .max_height(height)
                .auto_shrink([false, false])
                .show_rows(ui, row_height(), count, |ui, rows| {
                    for index in rows {
                        ui.push_id(index, |ui| self.catalog_row(ui, p, &cells, index));
                    }
                });
        });
        let selection = self.layout.catalog.chosen.len();
        if selection > 0 {
            label(ui, p, format!("Выбрано · {}", track_count(selection)), 11.0);
        } else {
            label(ui, p, "двойной клик — играть", 11.0);
        }
    }

    fn catalog_row(&mut self, ui: &mut Ui, p: Palette, cells: &[(Cell, f32)], index: usize) {
        let path = self.layout.catalog.rows[index].clone();
        let (rect, _) =
            ui.allocate_exact_size(vec2(ui.available_width(), row_height()), Sense::hover());
        let selected = self.layout.catalog.chosen.contains(&index);
        let current = self.state.queue.get(self.state.track) == Some(&path);
        let favorite = self.catalog.favorites.contains(&path);
        let body = Rect::from_min_max(rect.min + vec2(62.0, 0.0), rect.max - vec2(32.0, 0.0));
        let response = ui.interact(body, ui.scope_id().with("track"), Sense::click());
        let meta = self.catalog.track(&path);
        let title = self.display_title(&path);
        let missing = meta.is_some_and(|track| track.missing);
        response
            .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, title.as_ref()));
        if current || selected || response.hovered() {
            widgets::paint_chamfered_row(
                ui.painter(),
                rect,
                p.pan.lerp_to_gamma(
                    p.acc,
                    if selected || response.hovered() {
                        0.22
                    } else {
                        0.12
                    },
                ),
                if current { p.acc } else { p.ac2 },
            );
        }
        let mut favorite_click = false;
        let mut info_click = false;
        for (cell, rect) in cell_rects(rect, cells) {
            let text = match cell {
                Cell::Favorite => {
                    favorite_click = cell_button(
                        ui,
                        p,
                        rect,
                        ui.scope_id().with("favorite"),
                        if favorite { "♥" } else { "♡" },
                        "Избранное",
                        if favorite { p.acc } else { p.dim },
                    )
                    .clicked();
                    continue;
                }
                Cell::Info => {
                    info_click = cell_button(
                        ui,
                        p,
                        rect,
                        ui.scope_id().with("info"),
                        "i",
                        "Сведения о треке",
                        p.dim,
                    )
                    .clicked();
                    continue;
                }
                Cell::Sort(Sort::Order, _) if current && self.playing => {
                    widgets::icon(ui.painter(), rect.center(), Icon::Play, p.acc);
                    continue;
                }
                Cell::Sort(Sort::Order, _) => (index + 1).to_string(),
                Cell::Sort(Sort::Title, _) => {
                    if missing {
                        format!("{title} · файл не найден")
                    } else {
                        title.to_string()
                    }
                }
                Cell::Sort(Sort::Artist, _) => meta.map_or("—", artist).to_owned(),
                Cell::Sort(Sort::Album, _) => meta.map_or("—", album).to_owned(),
                Cell::Sort(Sort::Year, _) => meta
                    .and_then(|track| track.year)
                    .map_or_else(|| "—".into(), |year| year.to_string()),
                Cell::Sort(Sort::Time, _) => meta
                    .and_then(|track| track.duration)
                    .or_else(|| self.layout.track_info.duration(&path))
                    .map_or_else(|| "—".into(), time_label),
                Cell::Sort(Sort::Format, _) => format_label(&path, meta),
            };
            let color = if missing { p.dim } else { p.fg };
            trim(
                ui.painter(),
                rect.shrink2(vec2(5.0, 0.0)),
                &text,
                label_font(11.0),
                color,
            );
        }
        ui.painter()
            .hline(rect.x_range(), rect.bottom(), Stroke::new(1.0, p.line));
        if favorite_click {
            self.toggle_favorite(path.clone());
        }
        if info_click {
            self.layout.catalog.dialog = Some(Dialog::Info(path.clone()));
        }
        if response.double_clicked() {
            self.play_catalog_row(index);
        } else if response.clicked() {
            self.layout
                .catalog
                .select(index, ui.input(|input| input.modifiers));
        } else if response.secondary_clicked() && !selected {
            self.layout.catalog.select(index, egui::Modifiers::NONE);
        }
        response.context_menu(|ui| self.track_menu(ui, index, &path));
    }

    pub(super) fn play_catalog_row(&mut self, index: usize) {
        let Some((queue, track)) = playback_rows(&self.layout.catalog.rows, index, |path| {
            self.catalog.track(path).is_some_and(|track| track.missing)
        }) else {
            self.notify("ПЛЕЕР · ФАЙЛ ПРОПАЛ".into());
            return;
        };
        self.play_catalog_queue(queue, track);
    }

    fn track_menu(&mut self, ui: &mut Ui, index: usize, path: &Path) {
        let paths: Vec<_> = self
            .layout
            .catalog
            .chosen
            .iter()
            .filter_map(|&index| self.layout.catalog.rows.get(index).cloned())
            .collect();
        if ui.button("Играть").clicked() {
            self.play_catalog_row(index);
            ui.close();
        }
        if ui.button("Запустить волну по треку").clicked() {
            self.start_wave(crate::ui::player::wave::WaveAnchor::Track(path.to_path_buf()));
            ui.close();
        }
        if ui.button("Играть следующим").clicked() {
            self.edit_queue(Edit::Next(paths.clone()));
            ui.close();
        }
        if ui.button("В очередь").clicked() {
            self.edit_queue(Edit::Append(paths.clone()));
            ui.close();
        }
        let mut append = None;
        ui.menu_button("В плейлист", |ui| {
            if ui.button("Новый плейлист…").clicked() {
                self.name_playlist(paths.clone());
                ui.close();
            }
            for playlist in &self.catalog.playlists {
                if ui.button(&playlist.name).clicked() {
                    append = Some(playlist.id);
                    ui.close();
                }
            }
        });
        if let Some(id) = append {
            self.library_command(Command::AppendPlaylist(id, paths.clone()));
        }
        let favorite = !paths
            .iter()
            .all(|path| self.catalog.favorites.contains(path));
        if ui
            .button(if favorite {
                "В избранное"
            } else {
                "Убрать из избранного"
            })
            .clicked()
        {
            self.set_favorite(paths, favorite);
            ui.close();
        }
        if ui.button("Показать в папке").clicked() {
            if let Err(error) = reveal(path) {
                self.notify(format!("Папка · {error}"));
            }
            ui.close();
        }
        if ui.button("Свойства").clicked() {
            self.layout.catalog.dialog = Some(Dialog::Info(path.to_owned()));
            ui.close();
        }
    }

    pub(super) fn queue(&mut self, ui: &mut Ui, p: Palette) {
        let count = self.state.queue.len();
        let header = if self.wave_session.active {
            format!("ОЧЕРЕДЬ · ВОЛНА · {count}")
        } else {
            format!("ОЧЕРЕДЬ · {count}")
        };
        label(ui, p, header, 11.0);
        if count == 0 {
            label(ui, p, "пусто — добавь файлы", 11.0);
        }
        let mut edit = None;
        let mut play = None;
        let elapsed = self.animation_start.elapsed().as_secs_f32();
        let stacked = ui.available_width() < 245.0;
        let height = (ui.available_height() - if stacked { 79.0 } else { 48.0 }).max(0.0);
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            egui::ScrollArea::vertical()
                .id_salt("queue-list")
                .max_height(height)
                .auto_shrink([false, false])
                .show_rows(ui, row_height(), count, |ui, rows| {
                    for row in rows {
                        let index = self.queue_index(row);
                        let path = &self.state.queue[index];
                        let (rect, _) =
                            ui.allocate_exact_size(
                                vec2(ui.available_width(), row_height()),
                                Sense::hover(),
                            );
                        let (body, remove) = rect.split_left_right_at_x(rect.right() - 25.0);
                        let id = ui.scope_id().with(("queue", index));
                        let response = ui.interact(body, id, Sense::click_and_drag());
                        let current = index == self.state.track;
                        let hover = response.dnd_hover_payload::<usize>().is_some();
                        if current || hover || response.hovered() {
                            widgets::paint_chamfered_row(
                                ui.painter(),
                                rect,
                                p.pan.lerp_to_gamma(p.acc, 0.19),
                                if current { p.acc } else { p.ac2 },
                            );
                        }
                        let title = self.display_title(path);
                        response.widget_info(|| {
                            egui::WidgetInfo::labeled(egui::Role::Button, true, title.as_ref())
                        });
                        let text_rect = body.shrink2(vec2(7.0, 0.0));
                        let color = if self.catalog.track(path).is_some_and(|track| track.missing) {
                            p.dim
                        } else {
                            p.fg
                        };
                        let font = label_font(11.0);
                        let number = ui.painter().layout_no_wrap(
                            format!("{} · ", row + 1),
                            font.clone(),
                            color,
                        );
                        let (number_rect, title_rect) = text_rect.split_left_right_at_x(
                            (text_rect.left() + number.size().x).min(text_rect.right()),
                        );
                        let origin = pos2(
                            number_rect.left(),
                            number_rect.center().y - number.size().y * 0.5,
                        );
                        ui.painter()
                            .with_clip_rect(number_rect)
                            .galley(origin, number, color);
                        widgets::marquee(ui, title_rect, &title, font, color, elapsed);
                        ui.painter().hline(
                            rect.x_range(),
                            rect.bottom(),
                            Stroke::new(1.0, if hover { p.acc } else { p.line }),
                        );
                        let remove = cell_button(
                            ui,
                            p,
                            remove,
                            id.with("remove"),
                            "×",
                            "Убрать из очереди",
                            p.dim,
                        );
                        if remove.clicked() {
                            edit = Some(Edit::Remove(index));
                        }
                        if response.clicked() {
                            play = Some(index);
                        }
                        if response.drag_started() {
                            response.dnd_set_drag_payload(index);
                        }
                        if let Some(from) = response.dnd_release_payload::<usize>() {
                            edit = Some(Edit::Move {
                                from: *from,
                                to: index,
                            });
                        }
                    }
                });
        });
        if let Some(edit) = edit {
            self.edit_queue(edit);
        }
        if let Some(track) = play {
            self.cue(track, 0.0, false);
        }
        horizontal_line(ui, ui.cursor().top() + 2.0, p);
        ui.add_space(7.0);
        ui.add_enabled_ui(!self.state.queue.is_empty(), |ui| {
            let buttons = |ui: &mut Ui| {
                if button(ui, p, "ОЧИСТИТЬ", false).clicked() {
                    self.edit_queue(Edit::Clear);
                }
                if button(ui, p, "В ПЛЕЙЛИСТ", false).clicked() {
                    self.name_playlist(self.queue_paths());
                }
            };
            if stacked {
                ui.vertical(buttons);
            } else {
                ui.horizontal(buttons);
            }
        });
    }

    pub(super) fn catalog_dialogs(&mut self, ctx: &egui::Context, p: Palette) {
        let Some(mut dialog) = self.layout.catalog.dialog.take() else {
            return;
        };
        let response = egui::Modal::new(Id::unique("catalog-dialog"))
            .frame(panel(p, 16, 14))
            .show(ctx, |ui| {
                ui.set_width((ctx.content_rect().width() - 44.0).clamp(220.0, 480.0));
                match &mut dialog {
                    Dialog::Info(path) => {
                        let meta = self.catalog.track(path);
                        ui.heading("СВЕДЕНИЯ О ТРЕКЕ");
                        for (title, text) in [
                            ("Название", self.display_title(path).into_owned()),
                            ("Артист", meta.map_or("—", artist).into()),
                            ("Альбом", meta.map_or("—", album).into()),
                            ("Формат", format_label(path, meta)),
                            (
                                "Длительность",
                                meta.and_then(|track| track.duration)
                                    .or_else(|| self.layout.track_info.duration(path))
                                    .map_or_else(|| "—".into(), time_label),
                            ),
                        ] {
                            label(ui, p, title, 10.0);
                            ui.label(text);
                        }
                        button(ui, p, "ЗАКРЫТЬ", false).clicked()
                    }
                    Dialog::Name { name, id, paths } => {
                        ui.heading(if id.is_some() {
                            "ПЕРЕИМЕНОВАТЬ ПЛЕЙЛИСТ"
                        } else {
                            "СОХРАНИТЬ ПЛЕЙЛИСТ"
                        });
                        ui.add(egui::TextEdit::singleline(name).hint_text("Название плейлиста"));
                        ui.horizontal(|ui| {
                            let valid = !name.trim().is_empty();
                            if ui
                                .add_enabled_ui(valid, |ui| button(ui, p, "СОХРАНИТЬ", false))
                                .inner
                                .clicked()
                            {
                                let name = name.trim().to_owned();
                                let command = if let Some(id) = id {
                                    Command::RenamePlaylist(*id, name)
                                } else {
                                    Command::SavePlaylist(name, paths.clone())
                                };
                                return self.library_command(command);
                            }
                            button(ui, p, "ОТМЕНА", false).clicked()
                        })
                        .inner
                    }
                    Dialog::Delete(id, name) => {
                        ui.heading("УДАЛИТЬ ПЛЕЙЛИСТ?");
                        ui.label(name.as_str());
                        ui.horizontal(|ui| {
                            if button(ui, p, "УДАЛИТЬ", false).clicked()
                                && self.library_command(Command::DeletePlaylist(*id))
                            {
                                self.open_catalog(Page::Playlists);
                                return true;
                            }
                            button(ui, p, "ОТМЕНА", false).clicked()
                        })
                        .inner
                    }
                    Dialog::Folder(folder) => self.folder_dialog(ui, p, folder),
                }
            });
        if !response.inner && !response.should_close() {
            self.layout.catalog.dialog = Some(dialog);
        }
    }

    fn folder_dialog(&mut self, ui: &mut Ui, p: Palette, folder: &mut FolderPicker) -> bool {
        folder.poll(ui.ctx());
        ui.heading("ВЫБРАТЬ ПАПКУ С МУЗЫКОЙ");
        let jump = ui
            .horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut folder.input)
                        .desired_width((ui.available_width() - 94.0).max(100.0)),
                );
                if button(ui, p, "ПЕРЕЙТИ", false).clicked() {
                    entered_path(&folder.input)
                } else {
                    None
                }
            })
            .inner;
        let mut next = jump;
        if !folder.drives.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                for drive in &folder.drives {
                    let active = folder.path.starts_with(drive);
                    if button(ui, p, &drive.display().to_string(), active).clicked() {
                        next = Some(drive.clone());
                    }
                }
            });
        }
        if button(ui, p, "НА УРОВЕНЬ ВЫШЕ", false).clicked() {
            next = folder.path.parent().map(Path::to_path_buf);
        }
        if let Some(error) = &folder.error {
            label(ui, p, error, 11.0);
        }
        ui.spacing_mut().item_spacing.y = 0.0;
        let height = (ui.ctx().content_rect().height() * 0.46).clamp(75.0, 260.0);
        egui::ScrollArea::vertical()
            .id_salt(&folder.path)
            .max_height(height)
            .show_rows(ui, row_height(), folder.entries.len(), |ui, rows| {
                for index in rows {
                    let path = &folder.entries[index];
                    let name = path
                        .file_name()
                        .unwrap_or(path.as_os_str())
                        .to_string_lossy();
                    if list_line(ui, p, &name, "›", false) {
                        next = Some(path.clone());
                    }
                }
            });
        if let Some(path) = next {
            *folder = FolderPicker::open(path);
        }
        ui.horizontal(|ui| {
            let ready = folder.pending.is_none() && folder.error.is_none();
            if ui
                .add_enabled_ui(ready, |ui| button(ui, p, "ВЫБРАТЬ ЭТУ ПАПКУ", false))
                .inner
                .clicked()
                && self.library_command(Command::AddFolder(folder.path.clone()))
            {
                return true;
            }
            button(ui, p, "ОТМЕНА", false).clicked()
        })
        .inner
    }
}

fn reveal(path: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    let mut command = {
        let mut command = std::process::Command::new("explorer.exe");
        command.arg(format!("/select,{}", path.display()));
        command
    };
    #[cfg(not(windows))]
    let mut command = {
        let mut command = std::process::Command::new("xdg-open");
        command.arg(path.parent().unwrap_or(path));
        command
    };
    command.spawn().map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playback_queue_preserves_order_and_selected_occurrence() {
        let rows = ["a.wav", "missing.wav", "b.wav", "a.wav"].map(PathBuf::from);
        let missing = |path: &Path| path == Path::new("missing.wav");
        assert_eq!(
            playback_rows(&rows, 3, missing),
            Some((vec![rows[0].clone(), rows[2].clone(), rows[3].clone()], 2))
        );
        assert_eq!(playback_rows(&rows, 1, missing), None);
    }

    #[test]
    fn catalog_selection_combines_control_and_shift() {
        let mut view = CatalogUi::default();
        view.select(1, egui::Modifiers::NONE);
        view.select(3, egui::Modifiers::CTRL);
        assert_eq!(view.chosen, [1, 3].into());
        view.select(5, egui::Modifiers::SHIFT);
        assert_eq!(view.chosen, [3, 4, 5].into());
        view.select(4, egui::Modifiers::CTRL);
        assert_eq!(view.chosen, [3, 5].into());
    }

    #[test]
    fn release_scrolls_virtualized_catalog_of_ten_thousand_tracks() {
        let mut player = Player::with_state(Default::default());
        player.layout.catalog.page = Page::All;
        let tracks = (0..10_000)
            .map(|index| Track {
                path: format!("Track-{index:05}.wav").into(),
                title: format!("Track {index:05}"),
                artist: Some("Signal".into()),
                album: Some("Afterglow".into()),
                duration: Some(215.0),
                ..Track::default()
            })
            .collect();
        player.catalog = crate::library::Snapshot::new(
            tracks,
            Vec::new(),
            Default::default(),
            Default::default(),
        );
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::ui::theme::fonts());
        let p = crate::ui::theme::PALETTES[0];
        let mut times = Vec::new();
        for frame in 0..120 {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(780.0, 730.0))),
                time: Some(f64::from(frame) / 60.0),
                events: vec![
                    egui::Event::PointerMoved(pos2(350.0, 340.0)),
                    egui::Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Line,
                        delta: vec2(0.0, -3.0),
                        modifiers: egui::Modifiers::NONE,
                        source: egui::MouseWheelSource::Wheel,
                        phase: egui::TouchPhase::Move,
                    },
                ],
                ..Default::default()
            };
            let start = std::time::Instant::now();
            let mut output = ctx.run_ui(input, |ui| player.library(ui, p));
            assert!(output.shapes.len() < 500, "rendered too many rows");
            let _ = ctx.tessellate(output.shapes, output.pixels_per_point);
            output.textures_delta.clear();
            if frame > 4 {
                times.push(start.elapsed());
            }
        }
        assert_eq!(player.layout.catalog.rows.len(), 10_000);
        times.sort_unstable();
        let p95 = times[95 * times.len() / 100];
        println!("10,000 catalog rows, UI and tessellation p95: {p95:?}");
        if !cfg!(debug_assertions) {
            assert!(p95 < std::time::Duration::from_secs_f64(1.0 / 60.0));
        }
    }
}
