//! Lazy photographs for the currently displayed catalogue page.
use super::*;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

#[derive(Default)]
pub(super) struct MaterialThumbnails {
    results: HashMap<String, Result<PathBuf, String>>,
    pending: HashSet<String>,
}

impl Studio {
    pub(super) fn retry_material_images(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        div()
            .id("material-retry-images")
            .text_size(px(12.))
            .cursor_pointer()
            .child("Retry images")
            .on_click(cx.listener(|this, _, _, cx| {
                this.material_thumbnails
                    .results
                    .retain(|_, result| result.is_ok());
                cx.notify();
            }))
    }
    pub(super) fn request_material_thumbnails(&mut self, cx: &mut Context<Self>) {
        if !self.material.open {
            return;
        }
        let Some(directory) = lasercraft::material_thumbnails::cache_directory() else {
            return;
        };
        let available = 4usize.saturating_sub(self.material_thumbnails.pending.len());
        let urls: Vec<String> = self
            .material
            .materials
            .iter()
            .take(20)
            .filter_map(|row| row["thumbnail_url"].as_str())
            .filter(|url| {
                !self.material_thumbnails.results.contains_key(*url)
                    && !self.material_thumbnails.pending.contains(*url)
            })
            .take(available)
            .map(str::to_owned)
            .collect();
        for url in urls {
            if !self.material_thumbnails.pending.insert(url.clone()) {
                continue;
            }
            let directory = directory.clone();
            let fetch_url = url.clone();
            let allow_network = std::env::var("LASERCRAFT_MATERIAL_NETWORK").as_deref() != Ok("0");
            let task = cx.background_executor().spawn(async move {
                lasercraft::material_thumbnails::fetch(&fetch_url, &directory, allow_network)
            });
            cx.spawn(async move |view, cx| {
                let result = task.await;
                let _ = view.update(cx, |this, cx| {
                    this.material_thumbnails.pending.remove(&url);
                    this.material_thumbnails.results.insert(url, result);
                    cx.notify();
                });
            })
            .detach();
        }
    }

    pub(super) fn material_photograph(&self, size: f32, row: Option<&Value>) -> Div {
        let url = row.and_then(|row| row["thumbnail_url"].as_str());
        if let Some(Ok(path)) = url.and_then(|url| self.material_thumbnails.results.get(url)) {
            div()
                .w(px(size))
                .h(px(size))
                .flex_shrink_0()
                .overflow_hidden()
                .rounded(px(5.))
                .child(
                    img(path.clone())
                        .w_full()
                        .h_full()
                        .object_fit(ObjectFit::Contain),
                )
        } else {
            div().child(Self::material_illustration(size, row.is_none()))
        }
    }
}
