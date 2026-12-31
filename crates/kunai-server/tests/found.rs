//! How the instance is found: by search engines, by what draws a preview of a
//! link, and by an agent that knows its address alone. What is behind a pin or
//! a share link stays out of all of it.

mod common;

use common::*;
use kunai_cli::share::{self, Ask};
use kunai_core::keys::Seed;
use reqwest::blocking::Response;

const URL: &str = "https://pins.example";
const PUBLIC: [&str; 5] = ["/", "/welcome", "/cli", "/about", "/plans"];

fn h<'a>(r: &'a Response, k: &str) -> &'a str {
    r.headers().get(k).map(|v| v.to_str().unwrap()).unwrap_or("")
}
fn ask(url: &str, accept: &str) -> Response {
    http().get(url).header("Accept", accept).send().unwrap()
}
fn page(url: &str) -> String {
    ask(url, "text/html").text().unwrap()
}
/// What the one `<meta>` of this name says.
fn meta(html: &str, name: &str) -> Option<String> {
    let all: Vec<_> = ["name", "property"].iter().flat_map(|k| html.split(&format!("<meta {k}=\"{name}\" content=\"")).skip(1).collect::<Vec<_>>()).collect();
    assert!(all.len() < 2, "{name} is there {} times", all.len());
    all.first().and_then(|r| r.split_once('"')).map(|(v, _)| v.to_string())
}
fn title(html: &str) -> &str {
    html.split_once("<title>").unwrap().1.split_once("</title>").unwrap().0
}

#[test]
fn a_public_page_says_what_it_is_and_the_others_ask_not_to_be_listed() {
    let s = Server::start(&[("KUNAI_PUBLIC_URL", URL)]);
    let mut said = std::collections::BTreeSet::new();
    for at in PUBLIC {
        let p = page(&s.url(at));
        let words = meta(&p, "description").unwrap();
        assert!((50..=165).contains(&words.chars().count()), "{at}: {words}");
        assert!(title(&p).chars().count() < 70, "{at}: {}", title(&p));
        assert!(said.insert(words.clone()) && said.insert(title(&p).to_string()), "{at} says what another page says");
        assert_eq!(meta(&p, "robots"), None, "{at}");
        let own = format!("{URL}{at}");
        assert!(p.contains(&format!("<link rel=\"canonical\" href=\"{own}\">")), "{at}");
        assert_eq!((meta(&p, "og:url"), meta(&p, "og:description")), (Some(own), Some(words)), "{at}");
    }
    for at in ["/me", "/pins", "/signin", "/report"] {
        let p = page(&s.url(at));
        assert_eq!(meta(&p, "robots").as_deref(), Some("noindex"), "{at}");
        assert!(!p.contains("canonical") && meta(&p, "og:url").is_none(), "{at}");
    }
    // The first page has words for whoever cannot see icons, and leads on.
    let p = page(&s.url("/"));
    for to in ["/agents.txt", "/cli", "/about", "/plans"] {
        assert!(p.contains(&format!("href=\"{to}\"")), "the first page does not lead to {to}");
    }
    assert!(p.contains("itemtype=\"https://schema.org/WebApplication\""));
}

/// A preview is drawn in a chat that others read. It says that there is a
/// link, and neither the name of what it opens nor the link itself.
#[test]
fn a_preview_of_a_link_gives_nothing_away() {
    let s = Server::start(&[]);
    let seed = Seed::generate();
    let (pin, _) = s.publish(&seed, "# A merger nobody knows of\n");
    let l = share::create(&s.inst(), &seed, &pin, &Ask::default()).unwrap().link;
    let token = l.rsplit('/').next().unwrap().to_string();
    let p = page(&s.url(&format!("/s/{token}")));
    assert!(p.contains("A merger nobody knows of"));
    let head = p.split_once("</head>").unwrap().0;
    assert_eq!(meta(&p, "robots").as_deref(), Some("noindex"));
    assert!(!head.contains(&token) && !head.contains("canonical"));
    for k in ["og:title", "og:description", "og:image:alt"] {
        assert!(!meta(&p, k).unwrap().contains("merger"), "{k}");
    }
    assert!(meta(&p, "description").is_none());
}

/// What draws previews asks for anything at all, and may obey robots.txt. It
/// gets the card for every link, and the link is not used by that.
#[test]
fn a_chat_draws_the_card_of_a_link_without_opening_it() {
    let s = Server::start(&[]);
    let seed = Seed::generate();
    let (pin, _) = s.publish(&seed, "# A merger nobody knows of\n");
    let l = share::create(&s.inst(), &seed, &pin, &Ask { window: Some(3), ..Ask::default() }).unwrap().link;
    let as_bot = |u: &str, agent: &str| http().get(u).header("User-Agent", agent).header("Accept", "*/*").send().unwrap();
    let robots = get(&s.url("/robots.txt")).text().unwrap();
    for agent in [
        "Slackbot-LinkExpanding 1.0 (+https://api.slack.com/robots)",
        "Twitterbot/1.0",
        "facebookexternalhit/1.1",
        "Mozilla/5.0 (compatible; Discordbot/2.0)",
        "WhatsApp/2.23",
        "LinkedInBot/1.0",
        "TelegramBot (like TwitterBot)",
    ] {
        let r = as_bot(&l, agent);
        assert_eq!((r.status().as_u16(), h(&r, "x-robots-tag"), h(&r, "cache-control")), (200, "noindex", "no-store"), "{agent}");
        assert!(h(&r, "content-type").starts_with("text/html"), "{agent}");
        assert_eq!(h(&r, "kunai-pin"), "");
        let p = r.text().unwrap();
        assert!(!p.contains("merger") && !p.contains(l.rsplit('/').next().unwrap()), "{agent}");
        let card = meta(&p, "og:image").unwrap();
        assert_eq!(as_bot(&card, agent).status(), 200);
        // Nor does it tell whether a link works.
        assert_eq!(as_bot(&s.url(&format!("/s/{}", "A".repeat(43))), agent).text().unwrap(), p);
    }
    let opened = robots.split("\n\n").find(|g| g.contains("User-agent: Twitterbot\n")).unwrap();
    assert!(opened.contains("User-agent: Slackbot-LinkExpanding\n") && !opened.contains("Disallow: /s/"), "{opened}");
    // The three seconds begin with the first use, and that was none.
    std::thread::sleep(std::time::Duration::from_secs(4));
    assert_eq!(get(&l).text().unwrap(), "# A merger nobody knows of\n");
}

#[test]
fn the_icon_and_the_card_are_there_for_every_page() {
    let s = Server::start(&[]);
    for at in ["/", "/signin", "/about"] {
        let p = page(&s.url(at));
        for (tag, ctype, magic) in [
            ("<link rel=\"icon\" href=\"", "image/x-icon", &b"\0\0\x01\0"[..]),
            ("<link rel=\"icon\" type=\"image/svg+xml\" href=\"", "image/svg+xml", b"<svg"),
            ("<link rel=\"apple-touch-icon\" href=\"", "image/png", b"\x89PNG"),
        ] {
            let to = p.split_once(tag).unwrap_or_else(|| panic!("{at} has no {tag}")).1.split_once('"').unwrap().0;
            let r = get(&s.url(to));
            assert_eq!((r.status().as_u16(), h(&r, "content-type")), (200, ctype), "{at}");
            assert!(r.bytes().unwrap().starts_with(magic), "{at}: {to}");
        }
        // Whole, and from here: what draws a preview does not know the page.
        let card = meta(&p, "og:image").unwrap();
        assert_eq!(meta(&p, "twitter:card").as_deref(), Some("summary_large_image"));
        let r = get(&s.url(card.strip_prefix(&s.base).unwrap()));
        assert_eq!((r.status().as_u16(), h(&r, "content-type"), h(&r, "cross-origin-resource-policy")), (200, "image/png", "cross-origin"));
        let b = r.bytes().unwrap();
        let side = |i: usize| u32::from_be_bytes(b[i..i + 4].try_into().unwrap()).to_string();
        assert_eq!((meta(&p, "og:image:width"), meta(&p, "og:image:height")), (Some(side(16)), Some(side(20))));
        assert!(b.len() < 300 << 10, "some previews give up on a large picture: {}", b.len());
    }
    // Asked for by name, without having read a page.
    let r = get(&s.url("/favicon.ico"));
    assert_eq!((r.status().as_u16(), h(&r, "content-type"), h(&r, "cache-control")), (200, "image/x-icon", "public, max-age=86400"));
}

#[test]
fn the_map_lists_the_public_pages_and_no_other() {
    let s = Server::start(&[("KUNAI_PUBLIC_URL", URL)]);
    assert!(get(&s.url("/robots.txt")).text().unwrap().contains(&format!("\nSitemap: {URL}/sitemap.xml\n")));
    let r = get(&s.url("/sitemap.xml"));
    assert_eq!((r.status().as_u16(), h(&r, "content-type")), (200, "application/xml"));
    let t = r.text().unwrap();
    let listed: Vec<_> = t.split("<loc>").skip(1).map(|r| r.split_once("</loc>").unwrap().0.strip_prefix(URL).unwrap()).collect();
    assert_eq!(listed, PUBLIC);
}

/// Somebody gives an assistant a link, and it fetches that one page for them.
/// Such a fetcher obeys robots.txt, so it is let in; crawlers are not.
#[test]
fn an_assistant_may_open_the_link_it_was_given() {
    let s = Server::start(&[]);
    let text = get(&s.url("/robots.txt")).text().unwrap();
    let groups: Vec<&str> = text.split("\n\n").collect();
    let of = |agent: &str| *groups.iter().find(|g| g.lines().any(|l| l == format!("User-agent: {agent}"))).unwrap_or_else(|| panic!("{agent}: {text}"));
    for agent in ["ChatGPT-User", "Claude-User", "Perplexity-User", "MistralAI-User"] {
        let g = of(agent);
        assert!(!g.contains("Disallow: /s/"), "{agent}: {g}");
        for at in ["/p/", "/v/", "/api/", "/ipfs/", "/ipns/", "/report"] {
            assert!(g.lines().any(|l| l == format!("Disallow: {at}")), "{agent} {at}: {g}");
        }
    }
    assert!(of("*").contains("Disallow: /s/"));
    for crawler in ["GPTBot", "ClaudeBot", "Google"] {
        assert!(!text.contains(crawler));
    }
}

/// An agent that has the address of the instance and nothing else.
#[test]
fn an_agent_that_knows_the_address_alone_learns_the_rest() {
    let s = Server::start(&[]);
    let r = get(&s.url("/llms.txt"));
    assert_eq!((r.status().as_u16(), h(&r, "content-type")), (200, "text/plain; charset=utf-8"));
    let map = r.text().unwrap();
    assert!(map.starts_with("# kunai\n\n> ") && !map.contains("{{"), "{map}");
    // Each address of this instance in it opens, and is text.
    let to: Vec<_> = map.split(&format!("({}", s.base)).skip(1).map(|r| r.split_once(')').unwrap().0).collect();
    assert!(to.len() >= 5, "{to:?}");
    for at in to {
        let r = get(&s.url(at));
        assert!(r.status() == 200 && h(&r, "content-type").starts_with("text/") && !h(&r, "content-type").contains("html"), "{at}: {}", h(&r, "content-type"));
        assert!(!r.text().unwrap().contains("{{"), "{at}");
    }
    let markdown = "text/markdown, text/html, */*";
    let r = ask(&s.url("/"), markdown);
    assert_eq!((h(&r, "content-type"), h(&r, "vary")), ("text/markdown; charset=utf-8", "Accept"));
    assert_eq!(r.text().unwrap(), map);
    for at in ["/welcome", "/cli", "/about"] {
        assert_eq!(h(&ask(&s.url(at), "text/html"), "vary"), "Accept");
        let (r, named) = (ask(&s.url(at), markdown), get(&s.url(&format!("{at}.md"))));
        for r in [&r, &named] {
            assert_eq!((r.status().as_u16(), h(r, "content-type")), (200, "text/markdown; charset=utf-8"), "{at}");
        }
        let t = r.text().unwrap();
        assert!(t.starts_with("# "), "{at}: {t}");
        assert_eq!(t, named.text().unwrap());
    }
    for at in PUBLIC {
        assert_eq!(h(&get(&s.url(at)), "link"), "</agents.txt>; rel=\"help\"", "{at}");
    }
}

/// Fetch tools of agents name markdown before HTML. They get the exact text,
/// and not a page that they would have to take apart.
#[test]
fn a_link_gives_the_text_to_who_prefers_markdown() {
    let s = Server::start(&[]);
    let seed = Seed::generate();
    let (pin, _) = s.publish(&seed, "# Exact\n");
    let l = share::create(&s.inst(), &seed, &pin, &Ask::default()).unwrap().link;
    let r = ask(&l, "text/markdown, text/html, */*");
    assert_eq!((h(&r, "content-type"), h(&r, "vary"), h(&r, "kunai-number")), ("text/plain; charset=utf-8", "Accept", "1; latest"));
    assert_eq!(r.text().unwrap(), "# Exact\n");
    // A browser still gets a page.
    assert!(h(&ask(&l, "text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,*/*;q=0.8"), "content-type").starts_with("text/html"));
}
