use super::{close, open};
use crate::testing::{Session, options};

#[test]
fn a_session_outlives_each_command_until_it_is_closed() {
    let session = Session::new();
    let context = &session.context;
    let one = "data:text/html,<title>one</title>";
    let two = "data:text/html,<title>two</title><p style='height:3000px'>tall</p>";

    let first = open(context, one, &options()).unwrap();
    assert_eq!(first.json["started"], true);
    let again = open(context, two, &options()).unwrap();
    assert_eq!(again.json["started"], false);
    assert_eq!(again.json["tab"], first.json["tab"]);
    assert_eq!(again.json["title"], "two");

    let profile = context.store.load("test").unwrap().unwrap().profile;
    assert_eq!(close(context).unwrap().json["closed"], true);
    assert!(!profile.exists(), "the session's own profile is removed");
    assert_eq!(close(context).unwrap().json["closed"], false);
}
