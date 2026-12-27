//! A small web server that plays both services from memory.
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::oneshot,
};

#[derive(Clone, Debug)]
pub struct Request {
    pub method: String,
    pub path: String,
    pub query: HashMap<String, String>,
    pub headers: HashMap<String, String>,
    pub body: String,
}
impl Request {
    pub fn form(&self) -> HashMap<String, String> {
        pairs(&self.body)
    }
    fn bearer(&self) -> &str {
        self.headers
            .get("authorization")
            .and_then(|a| a.strip_prefix("Bearer "))
            .unwrap_or_default()
    }
}
pub fn pairs(text: &str) -> HashMap<String, String> {
    let url = reqwest::Url::parse(&format!("http://x/?{text}")).unwrap();
    url.query_pairs()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect()
}
pub struct Response {
    pub status: u16,
    pub headers: Vec<(&'static str, String)>,
    pub body: String,
}
pub fn ok(body: Value) -> Response {
    status(200, body)
}
pub fn status(status: u16, body: Value) -> Response {
    Response {
        status,
        headers: Vec::new(),
        body: body.to_string(),
    }
}

#[derive(Default)]
pub struct Site {
    pub requests: Vec<Request>,
    /// Entries by title, as the service keeps them.
    pub list: BTreeMap<i64, Value>,
    /// Answers to give before anything else, first to last.
    pub next: Vec<Response>,
    /// Tokens accepted right now.
    pub valid: Vec<String>,
    pub issued: u32,
    pub challenge: Option<String>,
    /// Hold a MyAnimeList acknowledgement after applying the PATCH.
    pub hold_patch: Option<(oneshot::Sender<()>, oneshot::Receiver<()>)>,
    pub hold_token: Option<(oneshot::Sender<()>, oneshot::Receiver<()>)>,
}
pub type Shared = Arc<Mutex<Site>>;

/// Titles known to both services: number, names, chapters.
pub const TITLES: [(i64, &str, &str, u32); 3] = [
    (30002, "Berserk", "ベルセルク", 0),
    (30013, "One Piece", "ワンピース", 0),
    (30656, "Vagabond", "バガボンド", 327),
];

pub async fn serve(site: Shared, answer: fn(&mut Site, &Request) -> Response) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let site = site.clone();
            tokio::spawn(async move {
                let mut raw = Vec::new();
                let mut part = [0u8; 8192];
                let head = loop {
                    if let Some(at) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                        break at;
                    }
                    match stream.read(&mut part).await {
                        Ok(n) if n > 0 => raw.extend_from_slice(&part[..n]),
                        _ => return,
                    }
                };
                let text = String::from_utf8_lossy(&raw[..head]).into_owned();
                let mut lines = text.split("\r\n");
                let mut first = lines.next().unwrap().split(' ');
                let method = first.next().unwrap().to_owned();
                let target = first.next().unwrap().to_owned();
                let headers: HashMap<String, String> = lines
                    .filter_map(|l| l.split_once(": "))
                    .map(|(k, v)| (k.to_lowercase(), v.to_owned()))
                    .collect();
                let length: usize = headers
                    .get("content-length")
                    .map_or(0, |l| l.parse().unwrap());
                let mut body = raw.split_off(head + 4);
                while body.len() < length {
                    let n = stream.read(&mut part).await.unwrap();
                    body.extend_from_slice(&part[..n]);
                }
                let (path, query) = target.split_once('?').unwrap_or((&target, ""));
                let request = Request {
                    method,
                    path: path.to_owned(),
                    query: pairs(query),
                    headers,
                    body: String::from_utf8(body).unwrap(),
                };
                let (reply, hold) = {
                    let mut site = site.lock().unwrap();
                    site.requests.push(request.clone());
                    let reply = if site.next.is_empty() {
                        answer(&mut site, &request)
                    } else {
                        site.next.remove(0)
                    };
                    let hold = if request.method == "PATCH" {
                        site.hold_patch.take()
                    } else if request.path == "/token" {
                        site.hold_token.take()
                    } else {
                        None
                    };
                    (reply, hold)
                };
                if let Some((arrived, resume)) = hold {
                    let _ = arrived.send(());
                    let _ = resume.await;
                }
                let mut out = format!(
                    "HTTP/1.1 {} X\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n",
                    reply.status,
                    reply.body.len()
                );
                for (name, value) in &reply.headers {
                    out.push_str(&format!("{name}: {value}\r\n"));
                }
                out.push_str("\r\n");
                out.push_str(&reply.body);
                let _ = stream.write_all(out.as_bytes()).await;
                let _ = stream.shutdown().await;
            });
        }
    });
    address
}

fn title(id: i64) -> Option<(i64, &'static str, &'static str, u32)> {
    TITLES.into_iter().find(|t| t.0 == id)
}

pub fn anilist(site: &mut Site, r: &Request) -> Response {
    if r.path == "/token" {
        let form = r.form();
        assert_eq!(form["grant_type"], "authorization_code");
        assert_eq!(form["client_secret"], "segreto");
        site.valid = vec!["al-code".into()];
        return ok(json!({"token_type":"Bearer","access_token":"al-code","expires_in":31536000}));
    }
    let body: Value = serde_json::from_str(&r.body).unwrap();
    let query = body["query"].as_str().unwrap();
    let vars = &body["variables"];
    let media = |id: i64| {
        let (id, name, native, chapters) = title(id)?;
        Some(
            json!({"id":id,"idMal":id-30000,"siteUrl":format!("https://anilist.co/manga/{id}"),"format":"MANGA",
            "status":"RELEASING","chapters":if chapters>0 {json!(chapters)} else {Value::Null},"volumes":null,
            "synonyms":["Altro nome"],"description":"Una <i>storia</i>.<br>Fine","startDate":{"year":1989},
            "title":{"romaji":name,"english":null,"native":native},"coverImage":{"large":"https://img.example/1.jpg"},
            "staff":{"edges":[{"role":"Story & Art","node":{"name":{"full":"Kentarou Miura"}}}]}}),
        )
    };
    let limits = |mut r: Response| {
        r.headers.push(("X-RateLimit-Limit", "90".into()));
        r
    };
    let bearer = r.bearer().to_owned();
    if query.contains("media(search") {
        let wanted = vars["search"].as_str().unwrap().to_lowercase();
        let found: Vec<Value> = TITLES
            .iter()
            .filter(|t| {
                t.1.to_lowercase().contains(&wanted) || wanted.contains(&t.1.to_lowercase())
            })
            .filter_map(|t| media(t.0))
            .collect();
        return limits(ok(json!({"data":{"Page":{"media":found}}})));
    }
    if !site.valid.contains(&bearer) {
        return status(
            400,
            json!({"errors":[{"message":"Invalid token","status":400}],"data":null}),
        );
    }
    let entry = |site: &Site, id: i64| site.list.get(&id).cloned().unwrap_or(Value::Null);
    if query.contains("Viewer") {
        return limits(ok(
            json!({"data":{"Viewer":{"id":7,"name":"lettore","mediaListOptions":{"scoreFormat":"POINT_10"}}}}),
        ));
    }
    if query.contains("MediaListCollection") {
        assert_eq!(vars["user"], 7);
        // One title for each part, and a list of the reader's own that repeats it.
        let ids: Vec<i64> = site.list.keys().copied().collect();
        let at = vars["chunk"].as_u64().unwrap() as usize - 1;
        let lists: Vec<Value> = ids
            .get(at)
            .map(|id| {
                let mut e = entry(site, *id);
                e["media"] = media(*id).unwrap();
                json!({"entries":[e]})
            })
            .into_iter()
            .collect();
        let twice = [lists.clone(), lists].concat();
        let more = at + 1 < ids.len();
        return ok(json!({"data":{"MediaListCollection":{"hasNextChunk":more,"lists":twice}}}));
    }
    if query.starts_with("mutation") {
        let id = vars["mediaId"].as_i64().unwrap();
        let e = site.list.entry(id).or_insert_with(|| {
            json!({"id":id*10,"mediaId":id,"status":"PLANNING","score":0,"progress":0,"progressVolumes":0,"private":false,
                "startedAt":{"year":null,"month":null,"day":null},"completedAt":null})
        });
        for (from, to) in [
            ("status", "status"),
            ("scoreRaw", "score"),
            ("progress", "progress"),
            ("progressVolumes", "progressVolumes"),
            ("startedAt", "startedAt"),
            ("completedAt", "completedAt"),
        ] {
            if let Some(v) = vars.get(from) {
                e[to] = v.clone();
            }
        }
        e["updatedAt"] = json!(1_700_000_000);
        return limits(ok(json!({"data":{"SaveMediaListEntry":e}})));
    }
    let id = vars["id"].as_i64().unwrap();
    match media(id) {
        Some(mut m) => {
            m["mediaListEntry"] = entry(site, id);
            limits(ok(json!({"data":{"Media":m}})))
        }
        None => status(
            404,
            json!({"errors":[{"message":"Not Found.","status":404}],"data":null}),
        ),
    }
}

pub fn myanimelist(site: &mut Site, r: &Request) -> Response {
    if r.path == "/token" {
        let form = r.form();
        assert_eq!(form["client_id"], "mal-client");
        match form["grant_type"].as_str() {
            "authorization_code" => {
                assert_eq!(form["code"], "codice");
                // PKCE of the plain kind: the verifier is the challenge.
                assert_eq!(Some(&form["code_verifier"]), site.challenge.as_ref());
            }
            "refresh_token" => {
                if form["refresh_token"] != format!("refresh-{}", site.issued) {
                    return status(400, json!({"error":"invalid_grant"}));
                }
            }
            other => panic!("{other}"),
        }
        site.issued += 1;
        // A new token revokes the one before.
        site.valid = vec![format!("mal-{}", site.issued)];
        return ok(
            json!({"token_type":"Bearer","expires_in":3600,"access_token":site.valid[0],
            "refresh_token":format!("refresh-{}", site.issued)}),
        );
    }
    let node = |id: i64| {
        let (id, name, ja, chapters) = title(id + 30000)?;
        Some(
            json!({"id":id-30000,"title":name,"main_picture":{"medium":"https://img.example/m.jpg"},
            "alternative_titles":{"synonyms":[],"en":name,"ja":ja},"start_date":"1989-08-25","synopsis":"…",
            "media_type":"manga","status":"currently_publishing","num_volumes":0,"num_chapters":chapters,
            "authors":[{"node":{"first_name":"Kentarou","last_name":"Miura"},"role":"Story & Art"}]}),
        )
    };
    if r.path == "/v2/manga" {
        assert!(r.headers.contains_key("x-mal-client-id") || !r.bearer().is_empty());
        assert!(r.query["q"].chars().count() <= 64);
        let wanted = r.query["q"].to_lowercase();
        let data: Vec<Value> = TITLES
            .iter()
            .filter(|t| t.1.to_lowercase().contains(&wanted))
            .map(|t| json!({"node":node(t.0-30000)}))
            .collect();
        return ok(json!({"data":data,"paging":{}}));
    }
    if !site.valid.iter().any(|v| v == r.bearer()) {
        return status(
            401,
            json!({"error":"invalid_token","message":"token is invalid"}),
        );
    }
    if r.path == "/v2/users/@me" {
        return ok(json!({"id":9,"name":"lettrice"}));
    }
    if r.path == "/v2/users/@me/mangalist" {
        let all: Vec<Value> = site
            .list
            .iter()
            .map(|(id, e)| json!({"node":node(*id),"list_status":e}))
            .collect();
        return ok(json!({"data":all,"paging":{}}));
    }
    let id: i64 = r.path.split('/').nth(3).unwrap().parse().unwrap();
    if r.method == "PATCH" {
        let e = site.list.entry(id).or_insert_with(|| {
            json!({"status":"plan_to_read","score":0,"num_volumes_read":0,"num_chapters_read":0,"is_rereading":false})
        });
        for (key, value) in r.form() {
            e[&key] = value
                .parse::<i64>()
                .map_or_else(|_| json!(value), |n| json!(n));
        }
        e["updated_at"] = json!("2026-12-21T10:00:00+00:00");
        return ok(e.clone());
    }
    match node(id) {
        Some(mut n) => {
            if let Some(e) = site.list.get(&id) {
                n["my_list_status"] = e.clone();
            }
            ok(n)
        }
        None => status(404, json!({"error":"not_found","message":""})),
    }
}
