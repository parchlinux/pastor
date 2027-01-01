use adw::prelude::*;

pub fn get_cache_path(url: &str) -> std::path::PathBuf {
    let mut cache_dir = gtk4::glib::user_cache_dir();
    cache_dir.push("pastor");
    cache_dir.push("screenshots");
    let _ = std::fs::create_dir_all(&cache_dir);

    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    std::hash::Hash::hash(url, &mut hasher);
    let hash = std::hash::Hasher::finish(&hasher);

    let ext = if url.ends_with(".png") {
        "png"
    } else if url.ends_with(".webp") {
        "webp"
    } else {
        "jpg"
    };

    cache_dir.push(format!("{:x}.{}", hash, ext));
    cache_dir
}

fn set_picture_scaled(picture: &gtk4::Picture, path: &std::path::Path, max_width: i32) {
    if let Ok(pixbuf) = gtk4::gdk_pixbuf::Pixbuf::from_file_at_scale(path, max_width, -1, true) {
        let texture = gtk4::gdk::Texture::for_pixbuf(&pixbuf);
        picture.set_paintable(Some(&texture));
    } else {
        picture.set_filename(Some(path));
    }
}

pub fn create_screenshot_widget(url: &str) -> gtk4::Widget {
    create_screenshot_thumbnail(url, 1280)
}

pub fn create_screenshot_thumbnail(url: &str, max_width: i32) -> gtk4::Widget {
    let overlay = gtk4::Overlay::builder()
        .height_request(240)
        .hexpand(true)
        .css_classes(["screenshot-real-card"])
        .build();

    let picture = gtk4::Picture::builder()
        .content_fit(gtk4::ContentFit::Contain)
        .can_shrink(true)
        .vexpand(true)
        .hexpand(true)
        .build();

    let spinner = gtk4::Spinner::builder()
        .spinning(true)
        .halign(gtk4::Align::Center)
        .valign(gtk4::Align::Center)
        .width_request(36)
        .height_request(36)
        .build();

    let cache_file = get_cache_path(url);
    let is_valid = if cache_file.is_file() {
        if let Ok(meta) = cache_file.metadata() {
            if meta.len() > 0 {
                true
            } else {
                let _ = std::fs::remove_file(&cache_file);
                false
            }
        } else {
            let _ = std::fs::remove_file(&cache_file);
            false
        }
    } else {
        false
    };

    if is_valid {
        set_picture_scaled(&picture, &cache_file, max_width);
        spinner.set_visible(false);
    } else {
        spinner.set_visible(true);
        let pic_clone = picture.clone();
        let spin_clone = spinner.clone();
        let url_string = url.to_string();
        let target_file = cache_file.clone();

        gtk4::glib::spawn_future_local(async move {
            let target_for_thread = target_file.clone();
            let res = tokio::task::spawn_blocking(
                move || -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
                    use std::io::Read;
                    const MAX_SCREENSHOT_BYTES: u64 = 10 * 1024 * 1024;
                    let agent = ureq::AgentBuilder::new()
                        .try_proxy_from_env(true)
                        .timeout(std::time::Duration::from_secs(8))
                        .build();
                    let resp = agent.get(&url_string).call()?;
                    let mut reader = resp.into_reader().take(MAX_SCREENSHOT_BYTES + 1);
                    let tmp_file = target_for_thread.with_extension("tmp");
                    let mut f = std::fs::File::create(&tmp_file)?;
                    let copied = std::io::copy(&mut reader, &mut f)?;
                    if copied > MAX_SCREENSHOT_BYTES {
                        let _ = std::fs::remove_file(&tmp_file);
                        return Err("screenshot exceeds 10 MiB limit".into());
                    }
                    std::fs::rename(&tmp_file, &target_for_thread)?;
                    Ok(())
                },
            )
            .await;

            if let Ok(Ok(())) = res {
                set_picture_scaled(&pic_clone, &target_file, max_width);
            }
            spin_clone.set_visible(false);
        });
    }

    overlay.set_child(Some(&picture));
    overlay.add_overlay(&spinner);
    overlay.upcast()
}
