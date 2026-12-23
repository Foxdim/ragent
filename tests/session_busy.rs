use ragent::session::Session;

#[test]
fn busy_role_is_detected_per_project() -> anyhow::Result<()> {
    let home = tempfile::tempdir()?;
    std::env::set_var("HOME", home.path());
    #[cfg(windows)]
    std::env::set_var("USERPROFILE", home.path());
    let root = tempfile::tempdir()?;
    let other = tempfile::tempdir()?;
    let session = Session::new(root.path())?;
    assert!(session.active_by_role("backend")?.is_none());
    let child = session.child("backend")?;
    assert!(session.active_by_role("backend")?.is_none());
    child.set_status("active")?;
    assert_eq!(
        session.active_by_role("backend")?.as_deref(),
        Some(child.id.as_str())
    );
    let other_session = Session::new(other.path())?;
    let other_child = other_session.child("backend")?;
    other_child.set_status("active")?;
    assert_eq!(
        session.active_by_role("backend")?.as_deref(),
        Some(child.id.as_str())
    );
    child.set_status("completed")?;
    assert!(session.active_by_role("backend")?.is_none());
    Ok(())
}
