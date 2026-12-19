use crate::cli::testing::{Session, run};

const PAGE: &str = concat!(
    "<title>Story</title><nav><a href=/menu>Menu</a></nav>",
    "<main><h1>Story</h1><p>Body text</p><button>Buy</button></main>",
    "<article><p>Aside</p></article><div style=height:3000px></div>",
    "<footer><a href=/far>Far</a></footer>",
);

#[test]
fn scopes_keep_to_main_content_the_viewport_refs_or_one_element() {
    let session = Session::open(PAGE);
    let snapshot = |words: &[&str]| {
        let argv = [&["snapshot"], words].concat();
        let text = run(&session.context, &argv).unwrap().text;
        text.lines().skip(1).collect::<Vec<_>>().join("\n")
    };
    let main = snapshot(&["--scope", "main"]);
    assert!(
        main.contains("# Story") && main.contains("button Buy"),
        "{main}"
    );
    assert!(!main.contains("Menu") && !main.contains("Aside"), "{main}");
    assert_eq!(snapshot(&["--within", "main"]), main);
    let buy = snapshot(&["--scope", "main,interactive"]);
    assert!(
        buy.starts_with("text: Story · Body text\n@") && buy.ends_with("button Buy"),
        "{buy}"
    );

    let seen = snapshot(&["--scope", "viewport"]);
    assert!(
        seen.contains("link Menu") && seen.contains("Aside"),
        "{seen}"
    );
    assert!(!seen.contains("Far"), "{seen}");
    let scrolled = run(&session.context, &["scroll", "down", "4000"])
        .unwrap()
        .text;
    let (_, page) = scrolled.split_once("\n\n").unwrap();
    assert!(
        page.contains("link Far") && !page.contains("# Story"),
        "{page}"
    );
}
