#![no_std]
use aidoku::{
	alloc::{String, Vec},
	imports::{
		defaults::{defaults_get, defaults_get_map},
		html::{Document, Element},
		net::Request,
		std::{current_date, parse_date},
	},
	prelude::*,
	BaseUrlProvider, BasicLoginHandler, Chapter, ContentRating, DeepLinkHandler, DeepLinkResult,
	FilterValue, Home, HomeComponent, HomeComponentValue, HomeLayout, ImageRequestProvider, Link,
	Listing, ListingKind, ListingProvider, Manga, MangaPageResult, MangaStatus, Page, PageContent,
	PageContext, Result, Source, Viewer, WebLoginHandler,
};

const DEFAULT_BASE_URL: &str = "https://miwumh.com";

struct MiwuSource;

fn normalize_base_url(input: &str) -> String {
	let trimmed = input.trim();
	if trimmed.is_empty() {
		return String::from(DEFAULT_BASE_URL);
	}
	let lower = trimmed.to_ascii_lowercase();
	let (scheme, rest) = if lower.starts_with("https://") {
		("https://", &trimmed[8..])
	} else if lower.starts_with("http://") {
		("http://", &trimmed[7..])
	} else {
		("https://", trimmed)
	};
	let host = rest
		.split(['/', '?', '#'])
		.next()
		.unwrap_or("")
		.trim();
	if host.is_empty() {
		String::from(DEFAULT_BASE_URL)
	} else {
		format!("{scheme}{host}")
	}
}

fn current_base_url() -> String {
	defaults_get::<String>("url")
		.map(|s| normalize_base_url(&s))
		.unwrap_or_else(|| String::from(DEFAULT_BASE_URL))
}

fn build_web_cookie_header() -> Option<String> {
	let map = defaults_get_map("web_login")?;
	let mut parts = Vec::new();
	for (k, v) in map {
		if k == "cf_clearance" || k.starts_with("__cf") || v.is_empty() {
			continue;
		}
		parts.push(format!("{k}={v}"));
	}
	if parts.is_empty() {
		None
	} else {
		Some(parts.join("; "))
	}
}

fn attach_auth_cookies(mut req: Request) -> Request {
	if let Some(cookie) = build_web_cookie_header() {
		req = req.header("Cookie", &cookie);
	}
	req
}

fn get_html(url: &str) -> Result<Document> {
	let req = attach_auth_cookies(Request::get(url)?);
	Ok(req.html()?)
}

fn extract_json_string(text: &str, key: &str) -> Option<String> {
	let pattern = format!("\"{key}\"");
	let start = text.find(&pattern)? + pattern.len();
	let rest = text[start..].trim_start();
	let rest = rest.strip_prefix(':')?.trim_start();
	let rest = rest.strip_prefix('"')?;
	let mut out = String::new();
	let mut escaped = false;
	for c in rest.chars() {
		if escaped {
			out.push(c);
			escaped = false;
		} else if c == '\\' {
			escaped = true;
		} else if c == '"' {
			return Some(out);
		} else {
			out.push(c);
		}
	}
	None
}

fn fetch_login_nonce(base: &str, fallback_html: Option<&str>) -> String {
	let ajax_url = format!("{base}/wp-admin/admin-ajax.php");
	if let Ok(req) = Request::post(&ajax_url) {
		let req = attach_auth_cookies(req)
			.header("Content-Type", "application/x-www-form-urlencoded")
			.header("X-Requested-With", "XMLHttpRequest")
			.header("Origin", base)
			.header("Referer", &format!("{base}/"))
			.body("action=wp_manga_refresh_nonce");
		if let Ok(text) = req.string() {
			if let Some(nonce) = extract_json_string(&text, "nonce") {
				if !nonce.is_empty() {
					return nonce;
				}
			}
		}
	}
	if let Some(html) = fallback_html {
		if let Some(idx) = html.find("var manga") {
			if let Some(nonce) = extract_json_string(&html[idx..], "nonce") {
				return nonce;
			}
		}
		if let Some(nonce) = extract_json_string(html, "nonce") {
			return nonce;
		}
	}
	String::new()
}

fn perform_basic_login(username: &str, password: &str) -> Result<bool> {
	let base = current_base_url();
	let ajax_url = format!("{base}/wp-admin/admin-ajax.php");
	let home_text = Request::get(&format!("{base}/"))?.string().ok();
	let nonce = fetch_login_nonce(&base, home_text.as_deref());
	let body = format!(
		"action=wp_manga_signin&login={}&pass={}&rememberme=forever&g-recaptcha-response=&nonce={}",
		encode_uri(username),
		encode_uri(password),
		encode_uri(&nonce)
	);
	let resp = Request::post(&ajax_url)?
		.header("Content-Type", "application/x-www-form-urlencoded")
		.header("X-Requested-With", "XMLHttpRequest")
		.header("Origin", &base)
		.header("Referer", &format!("{base}/"))
		.body(body)
		.send()?;
	let has_wp_cookie = resp
		.get_header("Set-Cookie")
		.map(|v| v.contains("wordpress_logged_in_"))
		.unwrap_or(false);
	let resp_text = resp.get_string().unwrap_or_default();
	let json_success =
		resp_text.contains("\"success\":true") || resp_text.contains("\"success\": true");
	if has_wp_cookie || json_success {
		return Ok(true);
	}
	if let Ok(check) = Request::get(&format!("{base}/"))?.html() {
		return Ok(check.select_first("body.logged-in").is_some());
	}
	Ok(false)
}

fn try_auto_relogin() -> bool {
	let is_logged_in = defaults_get::<String>("login").as_deref() == Some("logged_in");
	if !is_logged_in {
		return false;
	}
	let Some(username) = defaults_get::<String>("login.username") else {
		return false;
	};
	let Some(password) = defaults_get::<String>("login.password") else {
		return false;
	};
	if username.is_empty() || password.is_empty() {
		return false;
	}
	perform_basic_login(&username, &password).unwrap_or(false)
}

fn encode_uri(input: &str) -> String {
	let mut out = String::new();
	for &b in input.as_bytes() {
		match b {
			b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
				out.push(b as char);
			}
			b' ' => out.push('+'),
			_ => {
				const HEX: &[u8; 16] = b"0123456789ABCDEF";
				out.push('%');
				out.push(HEX[(b >> 4) as usize] as char);
				out.push(HEX[(b & 0x0F) as usize] as char);
			}
		}
	}
	out
}

fn extract_key(url: &str) -> Option<String> {
	let without_query = url.trim().split(['?', '#']).next().unwrap_or("");
	let trimmed = without_query.trim_end_matches('/');
	let lower = trimmed.to_ascii_lowercase();
	let path = if lower.starts_with("https://") {
		match trimmed[8..].find('/') {
			Some(idx) => &trimmed[8 + idx + 1..],
			None => "",
		}
	} else if lower.starts_with("http://") {
		match trimmed[7..].find('/') {
			Some(idx) => &trimmed[7 + idx + 1..],
			None => "",
		}
	} else if let Some(rest) = trimmed.strip_prefix('/') {
		rest
	} else {
		trimmed
	};
	let path = path.trim_matches('/');
	if path.is_empty() {
		None
	} else {
		Some(String::from(path))
	}
}

fn full_url(key: &str) -> String {
	let base = current_base_url();
	let clean = extract_key(key).unwrap_or_else(|| String::from(key.trim_matches('/')));
	format!("{base}/{clean}/")
}

fn resolve_url(base: &str, raw: &str) -> Option<String> {
	let s = raw.trim();
	if s.is_empty() || s.starts_with("data:") {
		return None;
	}
	let lower = s.to_ascii_lowercase();
	if lower.starts_with("https://") || lower.starts_with("http://") {
		Some(String::from(s))
	} else if s.starts_with("//") {
		Some(format!("https:{s}"))
	} else if s.starts_with('/') {
		Some(format!("{base}{s}"))
	} else {
		Some(format!("{base}/{s}"))
	}
}

fn extract_img_url(img: &Element, base: &str) -> Option<String> {
	for attr in [
		"abs:data-src",
		"abs:data-lazy-src",
		"abs:src",
		"data-src",
		"data-lazy-src",
		"src",
	] {
		if let Some(raw) = img.attr(attr) {
			if let Some(resolved) = resolve_url(base, &raw) {
				return Some(resolved);
			}
		}
	}
	None
}

fn parse_status(text: &str) -> MangaStatus {
	let t = text.trim();
	if t.contains("连载") || t.contains("Ongoing") {
		MangaStatus::Ongoing
	} else if t.contains("完结") || t.contains("Completed") {
		MangaStatus::Completed
	} else if t.contains("停刊") || t.contains("Canceled") {
		MangaStatus::Cancelled
	} else if t.contains("休刊") || t.contains("On Hold") {
		MangaStatus::Hiatus
	} else {
		MangaStatus::Unknown
	}
}

fn parse_chapter_number(title: &str, key: &str) -> Option<f32> {
	if let Some(idx) = key.find("c-") {
		let rest = &key[idx + 2..];
		let num: String = rest
			.chars()
			.take_while(|c| c.is_ascii_digit() || *c == '.')
			.collect();
		if let Ok(v) = num.parse::<f32>() {
			return Some(v);
		}
	}
	if let Some(idx) = title.find('第') {
		let rest = &title[idx + '第'.len_utf8()..];
		let num: String = rest
			.chars()
			.take_while(|c| c.is_ascii_digit() || *c == '.')
			.collect();
		if let Ok(v) = num.parse::<f32>() {
			return Some(v);
		}
	}
	None
}

fn parse_relative_or_date(text: &str) -> Option<i64> {
	let t = text.trim();
	if let Some(ts) = parse_date(t, "yyyy-MM-dd") {
		return Some(ts);
	}
	let now = current_date();
	let num_str: String = t.chars().take_while(|c| c.is_ascii_digit()).collect();
	if let Ok(n) = num_str.parse::<i64>() {
		if t.contains("分钟前") {
			return Some(now - n * 60);
		} else if t.contains("小时前") {
			return Some(now - n * 3600);
		} else if t.contains("天前") {
			return Some(now - n * 86400);
		} else if t.contains("周前") {
			return Some(now - n * 7 * 86400);
		}
	}
	None
}

fn parse_manga_items(html: &Document, base: &str) -> MangaPageResult {
	let mut entries = Vec::new();

	if let Some(items) = html.select("article.mkjp-sr__item") {
		for item in items {
			let Some(link) = item.select_first(".mkjp-sr__title a") else {
				continue;
			};
			let Some(href) = link.attr("href") else {
				continue;
			};
			let Some(key) = extract_key(&href) else {
				continue;
			};
			let title = link.text().unwrap_or_default();
			let cover = item
				.select_first(".mkjp-sr__cover img")
				.and_then(|img| extract_img_url(&img, base));
			let status = item
				.select_first(".mkjp-sr__status")
				.and_then(|el| el.text())
				.map(|t| parse_status(&t))
				.unwrap_or(MangaStatus::Unknown);
			entries.push(Manga {
				key,
				title,
				cover,
				status,
				..Default::default()
			});
		}
	}

	if entries.is_empty() {
		if let Some(items) = html.select(".page-item-detail") {
			for item in items {
				let Some(link) = item.select_first(".post-title a") else {
					continue;
				};
				let Some(href) = link.attr("href") else {
					continue;
				};
				let Some(key) = extract_key(&href) else {
					continue;
				};
				let title = link.text().unwrap_or_default();
				let cover = item
					.select_first(".item-thumb img")
					.and_then(|img| extract_img_url(&img, base));
				entries.push(Manga {
					key,
					title,
					cover,
					..Default::default()
				});
			}
		}
	}

	if entries.is_empty() {
		if let Some(items) = html.select("article.mkjp-rk__card") {
			for item in items {
				let Some(link) = item.select_first(".mkjp-rk__name a") else {
					continue;
				};
				let Some(href) = link.attr("href") else {
					continue;
				};
				let Some(key) = extract_key(&href) else {
					continue;
				};
				let title = link.text().unwrap_or_default();
				let cover = item
					.select_first(".mkjp-rk__cover img")
					.and_then(|img| extract_img_url(&img, base));
				entries.push(Manga {
					key,
					title,
					cover,
					..Default::default()
				});
			}
		}
	}

	let has_next_page = html.select_first(".wp-pagenavi a.nextpostslink").is_some();
	MangaPageResult {
		entries,
		has_next_page,
	}
}

fn map_genre_tag(tag: &str) -> Option<&'static str> {
	match tag.trim() {
		"BL" => Some("bl"),
		"全年龄" => Some("all-ages-manhwa"),
		"动画" => Some("animation"),
		"汉化同人志" => Some("doujinshi"),
		"汉化日漫" => Some("manga"),
		"英文漫画" => Some("en-manhwa"),
		"韩漫" => Some("manhwa"),
		_ => None,
	}
}

impl Source for MiwuSource {
	fn new() -> Self {
		Self
	}

	fn get_search_manga_list(
		&self,
		query: Option<String>,
		page: i32,
		filters: Vec<FilterValue>,
	) -> Result<MangaPageResult> {
		let base = current_base_url();
		let q = query.unwrap_or_default();
		let mut url = if page > 1 {
			format!("{base}/page/{page}/?s={}&post_type=wp-manga", encode_uri(&q))
		} else {
			format!("{base}/?s={}&post_type=wp-manga", encode_uri(&q))
		};

		let mut has_sort = false;
		for filter in filters {
			match filter {
				FilterValue::Text { id, value } if id == "author" && !value.trim().is_empty() => {
					url.push_str(&format!("&author={}", encode_uri(value.trim())));
				}
				FilterValue::Sort { id, index, .. } if id == "sort" => {
					has_sort = true;
					let order = match index {
						1 => "latest",
						2 => "rating",
						3 => "views",
						4 => "new-manga",
						_ => "",
					};
					if !order.is_empty() {
						url.push_str(&format!("&m_orderby={order}"));
					}
				}
				FilterValue::MultiSelect { id, included, .. } if id == "genre" => {
					for item in included {
						url.push_str(&format!("&genre%5B%5D={}", encode_uri(&item)));
					}
				}
				FilterValue::Select { id, value } if id == "genre" => {
					if let Some(slug) = map_genre_tag(&value) {
						url.push_str(&format!("&genre%5B%5D={slug}"));
					} else {
						url = if page > 1 {
							format!(
								"{base}/page/{page}/?s={}&post_type=wp-manga",
								encode_uri(&value)
							)
						} else {
							format!("{base}/?s={}&post_type=wp-manga", encode_uri(&value))
						};
					}
				}
				FilterValue::MultiSelect { id, included, .. } if id == "status" => {
					for item in included {
						url.push_str(&format!("&status%5B%5D={}", encode_uri(&item)));
					}
				}
				_ => {}
			}
		}

		if !has_sort && q.is_empty() {
			url.push_str("&m_orderby=latest");
		}

		let html = get_html(&url)?;
		Ok(parse_manga_items(&html, &base))
	}

	fn get_manga_update(
		&self,
		mut manga: Manga,
		needs_details: bool,
		needs_chapters: bool,
	) -> Result<Manga> {
		let base = current_base_url();
		let url = full_url(&manga.key);
		let mut html = get_html(&url)?;

		if html.select_first("body.logged-in").is_none()
			&& html.select_first(".mkjp-ea-badge").is_some()
			&& try_auto_relogin()
		{
			html = get_html(&url)?;
		}

		if needs_details {
			if let Some(title) = html.select_first(".mkjp-mh__title").and_then(|el| el.text()) {
				manga.title = title;
			}
			if let Some(cover) = html
				.select_first(".mkjp-mh__cover img")
				.and_then(|img| extract_img_url(&img, &base))
			{
				manga.cover = Some(cover);
			}
			let authors: Vec<String> = html
				.select(".mkjp-mh__by a")
				.map(|list| list.filter_map(|el| el.text()).collect())
				.unwrap_or_default();
			if !authors.is_empty() {
				manga.authors = Some(authors);
			}
			manga.description = html
				.select_first(".mkjp-summary__text")
				.and_then(|el| el.text());

			let mut tags = Vec::new();
			if let Some(genres) = html.select(".mkjp-mh__genres a") {
				for g in genres {
					if let Some(t) = g.text() {
						if !tags.contains(&t) {
							tags.push(t);
						}
					}
				}
			}
			if let Some(tag_els) = html.select(".mkjp-md__tags .tags-content a") {
				for el in tag_els {
					if let Some(t) = el.text() {
						if !tags.contains(&t) {
							tags.push(t);
						}
					}
				}
			}
			let is_safe = tags.iter().any(|t| t == "全年龄");
			if !tags.is_empty() {
				manga.tags = Some(tags);
			}
			manga.status = html
				.select_first(".mkjp-mh__badge")
				.and_then(|el| el.text())
				.map(|t| parse_status(&t))
				.unwrap_or(MangaStatus::Unknown);
			manga.content_rating = if is_safe {
				ContentRating::Safe
			} else {
				ContentRating::NSFW
			};
			manga.viewer = Viewer::Webtoon;
			manga.url = Some(url);
		}

		if needs_chapters {
			let mut chapters = Vec::new();
			if let Some(items) = html.select("li.mkjp-chapter") {
				for li in items {
					let link = li
						.select_first(".mkjp-chapter__text a")
						.or_else(|| li.select_first("a[href*='/manhwa/']"));
					let Some(link) = link else {
						continue;
					};
					let Some(href) = link.attr("href") else {
						continue;
					};
					let Some(key) = extract_key(&href) else {
						continue;
					};
					let title_text = link.text().unwrap_or_default();
					let chapter_number = parse_chapter_number(&title_text, &key);
					let date_uploaded = li
						.select_first(".chapter-release-date i")
						.and_then(|el| el.text())
						.and_then(|t| parse_relative_or_date(&t));
					let thumbnail = li
						.select_first(".mkjp-chapter__thumb img")
						.and_then(|img| extract_img_url(&img, &base));
					let locked = li.select_first(".mkjp-ea-badge").is_some();
					let ch_url = full_url(&key);
					chapters.push(Chapter {
						key,
						title: if title_text.is_empty() {
							None
						} else {
							Some(title_text)
						},
						chapter_number,
						date_uploaded,
						url: Some(ch_url),
						thumbnail,
						locked,
						..Default::default()
					});
				}
			}
			manga.chapters = Some(chapters);
		}

		Ok(manga)
	}

	fn get_page_list(&self, _manga: Manga, chapter: Chapter) -> Result<Vec<Page>> {
		let base = current_base_url();
		let url = full_url(&chapter.key);
		let mut html = get_html(&url)?;

		if html.select_first(".mkjp-ea-lock").is_some() {
			if try_auto_relogin() {
				html = get_html(&url)?;
			}
			if html.select_first(".mkjp-ea-lock").is_some() {
				bail!("本章节需要登录后阅读，请在图源设置中登录迷雾漫画账号");
			}
		}

		let mut pages = Vec::new();
		if let Some(imgs) = html.select(".reading-content img") {
			for img in imgs {
				let Some(img_url) = extract_img_url(&img, &base) else {
					continue;
				};
				pages.push(Page {
					content: PageContent::url(img_url),
					..Default::default()
				});
			}
		}

		Ok(pages)
	}
}

impl ListingProvider for MiwuSource {
	fn get_manga_list(&self, listing: Listing, page: i32) -> Result<MangaPageResult> {
		let base = current_base_url();
		let path = match listing.id.as_str() {
			"latest" => "",
			"ongoing" => "ongoing-manhwa",
			"completed" => "end-manhwa",
			"new" => "new-manhwa",
			"rankings" => "rankings",
			"zh-manhwa" => "zh-manhwa",
			"bl-manhwa" => "bl-manhwa",
			"gl-manhwa" => "gl-manhwa",
			"allages" => "allages-manhwa",
			"en-manhwa" => "en-manhwa",
			_ => "",
		};
		let url = match (path.is_empty(), page > 1) {
			(true, true) => format!("{base}/page/{page}/"),
			(true, false) => format!("{base}/"),
			(false, true) => format!("{base}/{path}/page/{page}/"),
			(false, false) => format!("{base}/{path}/"),
		};
		let html = get_html(&url)?;
		Ok(parse_manga_items(&html, &base))
	}
}

impl Home for MiwuSource {
	fn get_home(&self) -> Result<HomeLayout> {
		let latest_res = self.get_manga_list(
			Listing {
				id: String::from("latest"),
				name: String::from("最新更新"),
				kind: ListingKind::Default,
			},
			1,
		)?;

		let mut components = Vec::new();
		if !latest_res.entries.is_empty() {
			components.push(HomeComponent {
				title: Some(String::from("最新更新")),
				subtitle: None,
				value: HomeComponentValue::Scroller {
					entries: latest_res.entries.into_iter().map(Link::from).collect(),
					listing: Some(Listing {
						id: String::from("latest"),
						name: String::from("最新更新"),
						kind: ListingKind::Default,
					}),
				},
			});
		}
		if let Ok(rankings_res) = self.get_manga_list(
			Listing {
				id: String::from("rankings"),
				name: String::from("排行榜"),
				kind: ListingKind::Default,
			},
			1,
		) {
			if !rankings_res.entries.is_empty() {
				components.push(HomeComponent {
					title: Some(String::from("排行榜")),
					subtitle: None,
					value: HomeComponentValue::MangaList {
						ranking: true,
						page_size: Some(5),
						entries: rankings_res.entries.into_iter().map(Link::from).collect(),
						listing: Some(Listing {
							id: String::from("rankings"),
							name: String::from("排行榜"),
							kind: ListingKind::Default,
						}),
					},
				});
			}
		}
		Ok(HomeLayout { components })
	}
}

impl ImageRequestProvider for MiwuSource {
	fn get_image_request(&self, url: String, _context: Option<PageContext>) -> Result<Request> {
		let base = current_base_url();
		Ok(attach_auth_cookies(Request::get(&url)?).header("Referer", &format!("{base}/")))
	}
}

impl BaseUrlProvider for MiwuSource {
	fn get_base_url(&self) -> Result<String> {
		Ok(current_base_url())
	}
}

impl DeepLinkHandler for MiwuSource {
	fn handle_deep_link(&self, url: String) -> Result<Option<DeepLinkResult>> {
		let Some(path) = extract_key(&url) else {
			return Ok(None);
		};
		let parts: Vec<&str> = path.split('/').collect();
		if parts.len() >= 3 && parts[0] == "manhwa" {
			return Ok(Some(DeepLinkResult::Chapter {
				manga_key: format!("{}/{}", parts[0], parts[1]),
				key: path,
			}));
		}
		if parts.len() == 2 && parts[0] == "manhwa" {
			return Ok(Some(DeepLinkResult::Manga { key: path }));
		}
		Ok(None)
	}
}

impl BasicLoginHandler for MiwuSource {
	fn handle_basic_login(&self, _key: String, username: String, password: String) -> Result<bool> {
		perform_basic_login(&username, &password)
	}
}

impl WebLoginHandler for MiwuSource {
	fn handle_web_login(
		&self,
		_key: String,
		cookies: aidoku::HashMap<String, String>,
	) -> Result<bool> {
		Ok(cookies
			.keys()
			.any(|k| k.starts_with("wordpress_logged_in_")))
	}
}

register_source!(
	MiwuSource,
	ListingProvider,
	Home,
	ImageRequestProvider,
	BaseUrlProvider,
	DeepLinkHandler,
	BasicLoginHandler,
	WebLoginHandler
);
