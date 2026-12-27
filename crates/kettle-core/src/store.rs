//! The public parts of the Steam store. Buying happens on Steam's own site.

use crate::webapi;
use anyhow::Result;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use steam_vent_proto_steam::steammessages_storebrowse_steamclient as proto;

const API: &str = "https://store.steampowered.com/api";

/// Store front sections, each with app ids in display order.
pub type Section = (String, Vec<u32>);

/// Artwork and store details for an app.
#[derive(Debug, Clone, Default)]
pub struct StoreItem {
    pub id: u32,
    pub name: String,
    pub summary: String,
    pub developers: Vec<String>,
    pub cover: Option<String>,
    pub header: Option<String>,
    pub hero: Option<String>,
    pub price: Option<String>,
    pub original_price: Option<String>,
    pub discount: u32,
    pub free: bool,
    pub review: Option<String>,
    pub windows: bool,
    pub mac: bool,
    pub linux: bool,
}

pub async fn items(http: &reqwest::Client, apps: &[u32], country: &str) -> Result<Vec<StoreItem>> {
    let mut items = Vec::with_capacity(apps.len());
    for batch in apps.chunks(50) {
        let request = proto::CStoreBrowse_GetItems_Request {
            ids: batch
                .iter()
                .map(|id| proto::StoreItemID {
                    appid: Some(*id),
                    ..Default::default()
                })
                .collect(),
            context: Some(proto::StoreBrowseContext {
                language: Some("english".into()),
                country_code: Some(country.into()),
                steam_realm: Some(1),
                ..Default::default()
            })
            .into(),
            data_request: Some(proto::StoreBrowseItemDataRequest {
                include_assets: Some(true),
                include_platforms: Some(true),
                include_reviews: Some(true),
                include_basic_info: Some(true),
                ..Default::default()
            })
            .into(),
            ..Default::default()
        };
        let response: proto::CStoreBrowse_GetItems_Response =
            webapi::get(http, "IStoreBrowseService/GetItems", request).await?;
        items.extend(
            response
                .store_items
                .iter()
                .filter(|i| i.success() == 1)
                .map(read_item),
        );
    }
    Ok(items)
}

pub async fn search(http: &reqwest::Client, term: &str, country: &str) -> Result<Vec<u32>> {
    #[derive(Deserialize)]
    struct Found {
        #[serde(default)]
        items: Vec<Item>,
    }
    #[derive(Deserialize)]
    struct Item {
        id: u32,
        #[serde(rename = "type")]
        kind: String,
    }
    let found: Found = get(
        http,
        "storesearch/",
        &[("term", term), ("l", "english"), ("cc", country)],
    )
    .await?;
    Ok(found
        .items
        .into_iter()
        .filter(|i| i.kind == "app")
        .map(|i| i.id)
        .collect())
}

pub async fn front_page(http: &reqwest::Client, country: &str) -> Result<Vec<Section>> {
    #[derive(Deserialize)]
    struct Front {
        specials: Category,
        top_sellers: Category,
        new_releases: Category,
        coming_soon: Category,
    }
    #[derive(Deserialize)]
    struct Category {
        #[serde(default)]
        items: Vec<Item>,
    }
    #[derive(Deserialize)]
    struct Item {
        id: u32,
        /// 0 is an app; bundles and packages have other numbers.
        #[serde(rename = "type")]
        kind: u32,
    }
    let front: Front = get(
        http,
        "featuredcategories/",
        &[("l", "english"), ("cc", country)],
    )
    .await?;
    let section = |name: &str, category: Category| {
        let mut ids = Vec::new();
        for item in category.items.iter().filter(|i| i.kind == 0) {
            if !ids.contains(&item.id) {
                ids.push(item.id);
            }
        }
        (name.to_owned(), ids)
    };
    Ok(vec![
        section("Top sellers", front.top_sellers),
        section("On sale", front.specials),
        section("New releases", front.new_releases),
        section("Coming soon", front.coming_soon),
    ])
}

pub fn page_link(app: u32) -> String {
    format!("https://store.steampowered.com/app/{app}/")
}

async fn get<T: DeserializeOwned>(
    http: &reqwest::Client,
    path: &str,
    query: &[(&str, &str)],
) -> Result<T> {
    Ok(http
        .get(format!("{API}/{path}"))
        .query(query)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?)
}

fn read_item(item: &proto::StoreItem) -> StoreItem {
    let asset = |name: &str| {
        let format = item.assets.asset_url_format();
        (!name.is_empty() && !format.is_empty()).then(|| {
            format!(
                "https://shared.steamstatic.com/store_item_assets/{}",
                format.replace("${FILENAME}", name)
            )
        })
    };
    let best = &item.best_purchase_option;
    StoreItem {
        id: item.appid(),
        name: item.name().to_owned(),
        summary: item.basic_info.short_description().to_owned(),
        developers: item
            .basic_info
            .developers
            .iter()
            .map(|d| d.name().to_owned())
            .collect(),
        cover: asset(item.assets.library_capsule()),
        header: asset(item.assets.header()),
        hero: asset(item.assets.library_hero()),
        price: best.formatted_final_price.clone().filter(|p| !p.is_empty()),
        original_price: best
            .formatted_original_price
            .clone()
            .filter(|p| !p.is_empty()),
        discount: best.discount_pct().max(0) as u32,
        free: item.is_free(),
        review: item
            .reviews
            .summary_filtered
            .review_score_label
            .clone()
            .filter(|r| !r.is_empty()),
        windows: item.platforms.windows(),
        mac: item.platforms.mac(),
        linux: item.platforms.steamos_linux(),
    }
}
