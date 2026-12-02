use anyhow::Result;
use roxmltree::Document;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PodcastEpisode {
    pub title: String,
    pub audio_url: String,
    pub pub_date: String,
    pub description: String,
    pub duration: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PodcastFeed {
    pub title: String,
    pub author: String,
    pub description: String,
    pub artwork_url: String,
    pub feed_url: String,
    pub episodes: Vec<PodcastEpisode>,
}

pub async fn fetch_podcast_feed(feed_url: &str) -> Result<PodcastFeed> {
    let xml = lastwave_core::shared_http_client()
        .get(feed_url)
        .send()
        .await?
        .error_for_status()?
        .text()
        .await?;
    parse_podcast_rss(feed_url, &xml)
}

pub fn parse_podcast_rss(feed_url: &str, xml: &str) -> Result<PodcastFeed> {
    let doc = Document::parse(xml)?;
    let channel = doc
        .descendants()
        .find(|n| n.has_tag_name("channel"))
        .ok_or_else(|| anyhow::anyhow!("missing RSS channel element"))?;

    let mut feed = PodcastFeed {
        feed_url: feed_url.to_string(),
        ..Default::default()
    };

    for child in channel.children().filter(|n| n.is_element()) {
        match child.tag_name().name() {
            "title" if feed.title.is_empty() => {
                feed.title = child.text().unwrap_or("").trim().to_string();
            }
            "description" if feed.description.is_empty() => {
                feed.description = child.text().unwrap_or("").trim().to_string();
            }
            "author" if feed.author.is_empty() => {
                feed.author = child.text().unwrap_or("").trim().to_string();
            }
            "image" if feed.artwork_url.is_empty() => {
                if let Some(href) = child.attribute("href") {
                    feed.artwork_url = href.to_string();
                } else if let Some(url_node) = child.children().find(|n| n.has_tag_name("url")) {
                    feed.artwork_url = url_node.text().unwrap_or("").trim().to_string();
                }
            }
            "item" => {
                let mut ep = PodcastEpisode {
                    title: String::new(),
                    audio_url: String::new(),
                    pub_date: String::new(),
                    description: String::new(),
                    duration: String::new(),
                };
                for f in child.children().filter(|n| n.is_element()) {
                    match f.tag_name().name() {
                        "title" => ep.title = f.text().unwrap_or("").trim().to_string(),
                        "pubDate" => ep.pub_date = f.text().unwrap_or("").trim().to_string(),
                        "description" => {
                            ep.description = f.text().unwrap_or("").trim().to_string()
                        }
                        "duration" => ep.duration = f.text().unwrap_or("").trim().to_string(),
                        "enclosure" => {
                            if let Some(url) = f.attribute("url") {
                                ep.audio_url = url.to_string();
                            }
                        }
                        _ => {}
                    }
                }
                if !ep.title.is_empty() && !ep.audio_url.is_empty() {
                    feed.episodes.push(ep);
                }
            }
            _ => {}
        }
    }

    Ok(feed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_rss_podcast_feed() {
        let rss = r#"
        <rss version="2.0">
          <channel>
            <title>Rust Audio Cast</title>
            <description>Systems music engineering</description>
            <item>
              <title>Episode 1: CPAL &amp; Symphonia</title>
              <enclosure url="https://example.com/ep1.mp3" type="audio/mpeg" />
              <pubDate>Mon, 01 Jan 2026 00:00:00 GMT</pubDate>
            </item>
          </channel>
        </rss>"#;
        let feed = parse_podcast_rss("https://example.com/feed.xml", rss).unwrap();
        assert_eq!(feed.title, "Rust Audio Cast");
        assert_eq!(feed.episodes.len(), 1);
        assert_eq!(feed.episodes[0].audio_url, "https://example.com/ep1.mp3");
    }
}
