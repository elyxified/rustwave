use std::collections::HashMap;

pub const MUSIC_API: &str = "https://music.youtube.com/youtubei/v1";
pub const YOUTUBE_API: &str = "https://www.youtube.com/youtubei/v1";
pub const MUSIC_ORIGIN: &str = "https://music.youtube.com";
pub const YOUTUBE_ORIGIN: &str = "https://www.youtube.com";
pub const WEB_USER_AGENT: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:140.0) Gecko/20100101 Firefox/140.0";
pub const FALLBACK_WEB_KEY: &str = "AIzaSyC9XL3ZjWddXya6X74dJoCTL-WEYFDNX30";
pub const FALLBACK_WEB_VERSION: &str = "1.20260707.12.00";

pub const HOME_BROWSE_ID: &str = "FEmusic_home";
pub const NEW_RELEASES_BROWSE_ID: &str = "FEmusic_new_releases";
pub const CHARTS_BROWSE_ID: &str = "FEmusic_charts";

pub const SONGS_SEARCH_FILTER: &str = "EgWKAQIIAWoKEAkQBRAKEAMQBA==";
pub const ARTIST_SEARCH_FILTER: &str = "EgWKAQIgAWoKEAkQBRAKEAMQBA==";
pub const ALBUM_SEARCH_FILTER: &str = "EgWKAQIYAWoKEAkQBRAKEAMQBA==";
pub const PLAYLIST_SEARCH_FILTER: &str = "Eg-KAQwIABAAGAAgACgB";

#[derive(Debug, Clone, Copy)]
pub struct PlayerClient {
    pub name: &'static str,
    pub client_id: &'static str,
    pub version: &'static str,
    pub api_key: &'static str,
    pub user_agent: &'static str,
    pub os_name: Option<&'static str>,
    pub os_version: Option<&'static str>,
    pub device_make: Option<&'static str>,
    pub device_model: Option<&'static str>,
    pub android_sdk_version: Option<u32>,
}

impl PlayerClient {
    pub fn key(&self) -> String {
        format!("{}@{}", self.name, self.version)
    }

    pub fn origin(&self) -> &'static str {
        if self.name == "WEB_REMIX" {
            MUSIC_ORIGIN
        } else {
            YOUTUBE_ORIGIN
        }
    }

    pub fn referer(&self) -> &'static str {
        match self.name {
            "WEB_REMIX" => "https://music.youtube.com/",
            "TVHTML5" | "TVHTML5_SIMPLY_EMBEDDED_PLAYER" => "https://www.youtube.com/tv",
            "WEB_EMBEDDED_PLAYER" => "https://www.youtube.com/embed",
            _ => "https://www.youtube.com/",
        }
    }

    pub fn stream_headers(&self) -> HashMap<String, String> {
        let mut h = HashMap::new();
        h.insert("User-Agent".into(), self.user_agent.into());
        h.insert("X-YouTube-Client-Name".into(), self.client_id.into());
        h.insert("X-YouTube-Client-Version".into(), self.version.into());
        if matches!(
            self.name,
            "WEB_REMIX" | "TVHTML5" | "TVHTML5_SIMPLY_EMBEDDED_PLAYER" | "WEB_EMBEDDED_PLAYER" | "MWEB"
        ) {
            h.insert("Origin".into(), self.origin().into());
            h.insert("Referer".into(), self.referer().into());
        }
        h
    }

    pub fn context_json(&self, visitor_data: Option<&str>) -> serde_json::Value {
        let mut client = serde_json::Map::new();
        client.insert("clientName".into(), self.name.into());
        client.insert("clientVersion".into(), self.version.into());
        client.insert("hl".into(), "en".into());
        client.insert("gl".into(), "US".into());
        if let Some(os) = self.os_name {
            client.insert("osName".into(), os.into());
        }
        if let Some(osv) = self.os_version {
            client.insert("osVersion".into(), osv.into());
        }
        if let Some(make) = self.device_make {
            client.insert("deviceMake".into(), make.into());
        }
        if let Some(model) = self.device_model {
            client.insert("deviceModel".into(), model.into());
        }
        if let Some(sdk) = self.android_sdk_version {
            client.insert("androidSdkVersion".into(), sdk.into());
        }
        if let Some(vd) = visitor_data.filter(|s| !s.is_empty()) {
            client.insert("visitorData".into(), vd.into());
        }
        serde_json::json!({ "client": client })
    }
}

pub const WEB_REMIX_CLIENT: PlayerClient = PlayerClient {
    name: "WEB_REMIX",
    client_id: "67",
    version: FALLBACK_WEB_VERSION,
    api_key: FALLBACK_WEB_KEY,
    user_agent: WEB_USER_AGENT,
    os_name: None,
    os_version: None,
    device_make: None,
    device_model: None,
    android_sdk_version: None,
};

pub const PLAYER_CLIENTS: &[PlayerClient] = &[
    PlayerClient {
        name: "VISIONOS",
        client_id: "101",
        version: "0.1",
        api_key: "AIzaSyB-63vPrdThhKuerbB2N_l7Kwwcxj6yUAc",
        user_agent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Safari/605.1.15",
        os_name: Some("visionOS"),
        os_version: Some("1.3.21O771"),
        device_make: Some("Apple"),
        device_model: Some("RealityDevice14,1"),
        android_sdk_version: None,
    },
    PlayerClient {
        name: "IOS",
        client_id: "5",
        version: "21.26.4",
        api_key: "AIzaSyB-63vPrdThhKuerbB2N_l7Kwwcxj6yUAc",
        user_agent: "com.google.ios.youtube/21.26.4 (iPhone16,2; U; CPU iOS 18_3_2;)",
        os_name: Some("iPhone"),
        os_version: Some("18.3.2.22D82"),
        device_make: Some("Apple"),
        device_model: Some("iPhone16,2"),
        android_sdk_version: None,
    },
    PlayerClient {
        name: "IOS_MUSIC",
        client_id: "26",
        version: "7.27.0",
        api_key: "AIzaSyB-63vPrdThhKuerbB2N_l7Kwwcxj6yUAc",
        user_agent: "com.google.ios.youtubemusic/7.27.0 (iPhone16,2; U; CPU iOS 17_5_1 like Mac OS X;)",
        os_name: Some("iOS"),
        os_version: Some("17.5.1.21F90"),
        device_make: Some("Apple"),
        device_model: Some("iPhone16,2"),
        android_sdk_version: None,
    },
    PlayerClient {
        name: "ANDROID_MUSIC",
        client_id: "21",
        version: "7.27.52",
        api_key: "AIzaSyA8eiZmM1FaDVjRy-df2KTyQ_vz_yYM39w",
        user_agent: "com.google.android.apps.youtube.music/7.27.52 (Linux; U; Android 14; en_US; Pixel 8; Build/UD1A.230803.041) gzip",
        os_name: Some("Android"),
        os_version: Some("14"),
        device_make: Some("Google"),
        device_model: Some("Pixel 8"),
        android_sdk_version: Some(34),
    },
    PlayerClient {
        name: "TVHTML5",
        client_id: "7",
        version: "7.20260308.08.00",
        api_key: "AIzaSyAO_FJ2SlqAz8GlBg1fA54p0wDE7Xk80mU",
        user_agent: "Mozilla/5.0 (SMART-TV; Linux; Tizen 6.0) AppleWebKit/537.36 (KHTML, like Gecko) SamsungBrowser/4.0 Chrome/76.0.3809.146 TV Safari/537.36",
        os_name: None,
        os_version: None,
        device_make: None,
        device_model: None,
        android_sdk_version: None,
    },
    // Keep ANDROID_VR last using the shared valid mobile InnerTube API key (the previous 33-char key was truncated).
    PlayerClient {
        name: "ANDROID_VR",
        client_id: "28",
        version: "1.65.10",
        api_key: "AIzaSyB-63vPrdThhKuerbB2N_l7Kwwcxj6yUAc",
        user_agent: "com.google.android.apps.youtube.vr.oculus/1.65.10 (Linux; U; Android 12L; eureka-user Build/SQ3A.220605.009.A1) gzip",
        os_name: Some("Android"),
        os_version: Some("12L"),
        device_make: Some("Oculus"),
        device_model: Some("Quest 3"),
        android_sdk_version: Some(32),
    },
];
