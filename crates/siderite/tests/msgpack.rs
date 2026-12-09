//! MessagePack responses of derived models (feature `msgpack`).
#![cfg(feature = "msgpack")]
#![allow(clippy::unwrap_used)]

use serde_json::{Value, json};
use siderite::prelude::*;
use siderite::validation::DumpOptions;
use siderite::{MsgPack, MsgPackDump};
use siderite_testkit::{TestClient, TestResponse};

#[derive(Debug, Serialize, Deserialize, Validate, Schema)]
#[serde(rename_all = "camelCase")]
struct Item {
    item_id: u32,
    note: Option<String>,
}

#[model_hooks]
impl Item {
    #[computed_field]
    fn label(&self) -> String {
        format!("item-{}", self.item_id)
    }
}

fn item() -> Item {
    Item {
        item_id: 7,
        note: None,
    }
}

#[get("/item")]
async fn get_item() -> MsgPack<Item> {
    MsgPack(item())
}

#[get("/item/slim")]
async fn get_slim() -> MsgPackDump<Item> {
    MsgPackDump(item(), DumpOptions::new().exclude_none())
}

fn client() -> TestClient {
    let routes = routes![get_item, get_slim];
    TestClient::new(App::new().title("msgpack").version("1").routes(routes))
}

fn decode(res: &TestResponse) -> Value {
    let content_type = &res.headers["content-type"];
    assert_eq!(content_type, "application/vnd.msgpack");
    rmp_serde::from_slice(&res.body).unwrap()
}

#[tokio::test]
async fn models_dump_with_computed_fields() {
    let res = client().get("/item").await.unwrap();
    let want = json!({"itemId": 7, "note": null, "label": "item-7"});
    assert_eq!(decode(&res), want);
}

#[tokio::test]
async fn dump_options_apply() {
    let res = client().get("/item/slim").await.unwrap();
    assert_eq!(decode(&res), json!({"itemId": 7, "label": "item-7"}));
}

#[test]
fn openapi_documents_the_media_type() {
    let app = App::new().routes(routes![get_item]);
    let doc = app.openapi().unwrap().to_value();
    let ok = &doc["paths"]["/item"]["get"]["responses"]["200"];
    let content = &ok["content"]["application/vnd.msgpack"]["schema"];
    assert_eq!(content["$ref"], "#/components/schemas/Item");
}
