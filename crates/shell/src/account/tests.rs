use super::*;

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
struct Fake(Vec<String>);
impl Source for Fake {
    const NAME: &'static str = "Example";
    const FILE: &'static str = "sample.dpapi";
    const USER: Option<&'static str> = None;
    const PROMPT: &'static str = "Test";
    const INTERVAL: u64 = 60;
    const UNAVAILABLE: &'static str = "Not available";
    fn discover(_: &Login) -> Result<(String, Vec<Collection>), Fault> {
        unreachable!()
    }
    fn transfer(&mut self, _: &Login, _: &str) -> Result<(), Fault> {
        unreachable!()
    }
    fn pending(&self) -> usize {
        self.0.len()
    }
    fn discard(&mut self) {
        self.0.clear()
    }
    fn append_since(&mut self, from: &Self, n: usize) {
        self.0.extend_from_slice(&from.0[n..]);
    }
}
fn example() -> Saved<Fake> {
    Saved {
        login: Login { user: "test".into(), secret: "not-a-real-password".into() },
        owner: "a".into(),
        groups: vec![Collection { id: "1".into(), name: "One".into() }, Collection { id: "2".into(), name: "Two".into() }],
        selected: "1".into(),
        remote: true,
        data: Fake(vec!["edit".into()]),
    }
}
#[test]
fn destination_and_identity_are_bound_to_outstanding_work() {
    let mut s = example();
    assert_eq!(s.select("2"), Err(Fault::Conflict));
    assert_eq!(s.install(Login::default(), "b".into(), vec![]), Err(Fault::AccountChanged));
    assert_eq!(s.selected, "1");
    assert_eq!(s.login.secret, "not-a-real-password");
    s.data.discard();
    assert!(s.select("missing").is_err());
    s.select("2").unwrap();
    assert_eq!(s.selected, "2");
}

#[test]
fn writes_during_a_request_survive_the_reply() {
    let mut now = example();
    let mut reply = now.clone();
    reply.data.0.clear();
    now.data.0.push("new task".into());
    now.remote = false;
    reply.merge_local(&now, 1);
    assert!(!reply.remote);
    assert_eq!(reply.data.0, ["new task"]);
}
#[test]
fn a_confirmation_never_applies_to_a_later_edit() {
    let mut a = Account { saved: example(), confirm: Some(Manage::Discard), ..Default::default() };
    // Let the edit fail before writing anything. Returning to Home cancels the old question.
    assert_eq!(a.edit(|_, _| Err(Fault::Invalid)), Err(Fault::Invalid));
    assert!(a.confirm.is_none());
    a.saved.remote = false;
    assert_eq!(a.edit(|_, _| panic!("the PC field must never send a remote edit")), Err(Fault::Unavailable));
}
#[test]
fn a_confirmation_after_a_rate_limit_does_not_spin() {
    let mut a = Account { saved: example(), confirm: Some(Manage::Discard), retry: Some(Instant::now()), ..Default::default() };
    let (link, _) = Link::new(0);
    assert_eq!(a.manage(Manage::Poll, &link, |_| unreachable!()), Some(60_000));
}

#[test]
fn the_cache_and_queue_are_sealed_together() {
    let path = std::env::temp_dir().join(format!("test-account-{}.dpapi", secure::uuid()));
    let s = example();
    s.write(&path).unwrap();
    let b = std::fs::read(&path).unwrap();
    assert!(!String::from_utf8_lossy(&b).contains("not-a-real-password"));
    let recovered = Saved::<Fake>::read(&path).unwrap();
    assert_eq!(recovered.data.0, ["edit"]);
    std::fs::write(&path, b"bad").unwrap();
    assert!(matches!(Saved::<Fake>::read(&path), Err(Fault::Locked)));
    assert_eq!(std::fs::read(&path).unwrap(), b"bad");
    std::fs::remove_file(path).unwrap();
}
