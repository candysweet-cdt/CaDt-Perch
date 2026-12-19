//! Per-platform local presentation and serialized user actions.
use super::{Error, Profile, Site, store::Binding};
use crate::{
    app::types::{Notice, NoticeKind, PlatformState},
    core::model::{Account, PlatformId},
};
use std::collections::BTreeMap;

#[derive(Clone)]
pub(crate) struct Draft {
    pub platform: PlatformId,
    ticket: u64,
    before: Option<Binding>,
    pub profiles: Vec<Profile>,
    pub open: bool,
}
impl Draft {
    pub fn initial(&self) -> &str {
        self.before
            .as_ref()
            .map(|b| b.alias.as_str())
            .unwrap_or_default()
    }
    pub fn preferred(&self) -> Option<usize> {
        self.before
            .as_ref()
            .and_then(|b| self.profiles.iter().position(|p| *p == b.profile))
            .or_else(|| (self.profiles.len() == 1).then_some(0))
    }
}

pub(in crate::app) enum Mutation {
    Save {
        before: Option<Binding>,
        alias: String,
        profile: Profile,
    },
    Remove(Binding),
}

pub(in crate::app) enum Event {
    Load(PlatformId, Result<Vec<Binding>, Error>),
    Discover {
        platform: PlatformId,
        ticket: u64,
        result: Result<Vec<Profile>, Error>,
    },
    Save {
        platform: PlatformId,
        ticket: u64,
        result: Result<(Vec<Binding>, Option<String>), Error>,
        open: bool,
    },
    Open {
        platform: PlatformId,
        ticket: u64,
        id: String,
        result: Result<(), Error>,
    },
}

enum Pending {
    Discover {
        ticket: u64,
        edit: Option<Binding>,
        open: bool,
    },
    Prompt(u64),
    Save(u64),
    Open(u64),
}
struct Page {
    view: PlatformState,
    entries: Vec<Binding>,
    ready: bool,
    pending: Option<Pending>,
    draft: Option<Draft>,
    lost: Option<String>,
}
impl Default for Page {
    fn default() -> Self {
        let view = PlatformState {
            accounts_loading: true,
            ..Default::default()
        };
        Self {
            view,
            entries: Vec::new(),
            ready: false,
            pending: None,
            draft: None,
            lost: None,
        }
    }
}
impl Page {
    fn replace(&mut self, entries: Vec<Binding>, selected: Option<String>) {
        self.entries = entries;
        self.view.accounts = self
            .entries
            .iter()
            .map(|b| Account {
                id: b.id.clone(),
                label: b.alias.clone(),
                detail: format!("Edge · {}", b.profile.label()),
                current: false,
                last_started_at: None,
                source: crate::core::model::AccountSource::Desktop,
                auth_platform: None,
            })
            .collect();
        self.view.selected = selected.filter(|key| self.entries.iter().any(|b| &b.id == key));
    }
    fn change(&mut self, text: &str, kind: NoticeKind) {
        self.view.notice = Some(Notice {
            kind,
            text: text.into(),
        });
    }
    fn selected(&self) -> Option<&Binding> {
        self.entries
            .iter()
            .find(|b| Some(&b.id) == self.view.selected.as_ref())
    }
}

#[derive(Default)]
pub(crate) struct Book {
    pages: BTreeMap<PlatformId, Page>,
    next: u64,
}
impl Book {
    pub(in crate::app) fn new(ids: impl IntoIterator<Item = PlatformId>) -> Self {
        Self {
            pages: ids
                .into_iter()
                .filter(|id| Site::of(*id).is_some())
                .map(|id| (id, Page::default()))
                .collect(),
            next: 0,
        }
    }
    pub(crate) fn view(&self, id: PlatformId) -> Option<&PlatformState> {
        self.pages.get(&id).map(|p| &p.view)
    }
    pub(crate) fn available(&self, id: PlatformId) -> bool {
        self.pages
            .get(&id)
            .is_some_and(|p| p.ready && p.pending.is_none())
    }
    pub(crate) fn busy(&self, id: PlatformId) -> bool {
        self.pages
            .get(&id)
            .is_some_and(|p| p.view.accounts_loading || p.pending.is_some())
    }
    pub(in crate::app) fn guide_failed(&mut self, id: PlatformId) {
        if let Some(p) = self.pages.get_mut(&id) {
            p.change(
                "未能打开官方说明，请在官方客户端查看。",
                NoticeKind::Warning,
            );
        }
    }
    pub(crate) fn needs_rebind(&self, id: PlatformId) -> bool {
        self.pages
            .get(&id)
            .is_some_and(|p| p.lost.is_some() && p.lost == p.view.selected)
    }
    pub(crate) fn select(&mut self, id: PlatformId, key: &str) -> bool {
        if let Some(p) = self.pages.get_mut(&id)
            && p.entries.iter().any(|e| e.id == key)
        {
            p.view.selected = Some(key.to_string());
            return true;
        }
        false
    }
    pub(in crate::app) fn abandon_prompt(&mut self, platform: PlatformId) {
        if let Some(p) = self.pages.get_mut(&platform)
            && matches!(
                p.pending,
                Some(Pending::Discover { .. } | Pending::Prompt(_))
            )
        {
            p.pending = None;
            p.draft = None;
            p.view.notice = None;
        }
    }
    fn ticket(&mut self) -> u64 {
        self.next += 1;
        self.next
    }
    pub(in crate::app) fn prepare(
        &mut self,
        platform: PlatformId,
        edit: bool,
        open: bool,
    ) -> Option<u64> {
        if !self.available(platform) {
            return None;
        }
        let ticket = self.ticket();
        let p = self.pages.get_mut(&platform)?;
        let edit = if edit {
            Some(p.selected()?.clone())
        } else {
            None
        };
        p.pending = Some(Pending::Discover { ticket, edit, open });
        p.change("正在检查 Edge 资料…", NoticeKind::Info);
        Some(ticket)
    }
    pub(crate) fn take_draft(&mut self, id: PlatformId) -> Option<Draft> {
        self.pages.get_mut(&id)?.draft.take()
    }
    pub(crate) fn has_draft(&self, id: PlatformId) -> bool {
        self.pages.get(&id).is_some_and(|p| p.draft.is_some())
    }
    pub(in crate::app) fn save_draft(
        &mut self,
        draft: Draft,
        result: Option<(String, usize)>,
    ) -> Option<(Mutation, u64, bool)> {
        let page = self.pages.get_mut(&draft.platform)?;
        if !matches!(page.pending,Some(Pending::Prompt(t)) if t==draft.ticket) {
            return None;
        }
        page.pending = None;
        page.view.notice = None;
        let (alias, index) = result?;
        let profile = draft.profiles.get(index)?.clone();
        page.pending = Some(Pending::Save(draft.ticket));
        page.change("正在保存本机绑定…", NoticeKind::Info);
        Some((
            Mutation::Save {
                before: draft.before,
                alias,
                profile,
            },
            draft.ticket,
            draft.open,
        ))
    }
    pub(in crate::app) fn remove(&mut self, id: PlatformId, key: &str) -> Option<(Mutation, u64)> {
        if !self.available(id) {
            return None;
        }
        let ticket = self.ticket();
        let p = self.pages.get_mut(&id)?;
        let before = p.entries.iter().find(|b| b.id == key)?.clone();
        p.pending = Some(Pending::Save(ticket));
        p.change("正在移除本机绑定…", NoticeKind::Info);
        Some((Mutation::Remove(before), ticket))
    }
    pub(in crate::app) fn launch(
        &mut self,
        id: PlatformId,
        key: &str,
    ) -> Option<(Site, Profile, u64)> {
        if !self.available(id) {
            return None;
        }
        let ticket = self.ticket();
        let p = self.pages.get_mut(&id)?;
        let profile = p
            .selected()
            .filter(|binding| binding.id == key)?
            .profile
            .clone();
        p.pending = Some(Pending::Open(ticket));
        p.change("正在打开官方账号页…", NoticeKind::Info);
        Some((Site::of(id)?, profile, ticket))
    }

    pub(in crate::app) fn apply(&mut self, event: Event) -> Option<(PlatformId, String)> {
        use NoticeKind::{Info, Warning};
        match event {
            Event::Load(id, result) => {
                let p = self.pages.get_mut(&id)?;
                if !p.view.accounts_loading {
                    return None;
                }
                p.view.accounts_loading = false;
                match result {
                    Ok(entries) => {
                        p.ready = true;
                        let sole = (entries.len() == 1).then(|| entries[0].id.clone());
                        p.replace(entries, sole);
                    }
                    Err(err) => p.change(err.text(), Warning),
                }
            }
            Event::Discover {
                platform,
                ticket,
                result,
            } => {
                let p = self.pages.get_mut(&platform)?;
                if !matches!(p.pending,Some(Pending::Discover{ticket:t,..}) if t==ticket) {
                    return None;
                }
                let Some(Pending::Discover { edit, open, .. }) = p.pending.take() else {
                    return None;
                };
                match result {
                    Ok(mut profiles) => {
                        profiles.retain(|profile| {
                            !p.entries.iter().any(|b| {
                                Some(&b.id) != edit.as_ref().map(|x| &x.id)
                                    && b.profile.label() == profile.label()
                            })
                        });
                        if profiles.is_empty() {
                            p.change(Error::ProfileUsed.text(), Warning);
                            return None;
                        }
                        p.pending = Some(Pending::Prompt(ticket));
                        p.view.notice = None;
                        p.draft = Some(Draft {
                            platform,
                            ticket,
                            before: edit,
                            profiles,
                            open,
                        });
                    }
                    Err(err) => p.change(err.text(), Warning),
                }
            }
            Event::Save {
                platform,
                ticket,
                result,
                open,
            } => {
                let p = self.pages.get_mut(&platform)?;
                if !matches!(p.pending,Some(Pending::Save(t))if t==ticket) {
                    return None;
                }
                p.pending = None;
                match result {
                    Ok((entries, key)) => {
                        p.lost = None;
                        let selected = key.clone().or_else(|| p.view.selected.clone());
                        p.replace(entries, selected);
                        p.change("已更新本机浏览器绑定。", Info);
                        if open {
                            return key.map(|key| (platform, key));
                        }
                    }
                    Err(err) => p.change(err.text(), Warning),
                }
            }
            Event::Open {
                platform,
                ticket,
                id,
                result,
            } => {
                let p = self.pages.get_mut(&platform)?;
                if !matches!(p.pending,Some(Pending::Open(t))if t==ticket) {
                    return None;
                }
                p.pending = None;
                match result {
                    Ok(()) => {
                        if p.lost.as_deref() == Some(&id) {
                            p.lost = None;
                        }
                        p.change("已请求 Edge 打开官方网站；请核对网页与客户端账号。", Info);
                    }
                    Err(err) => {
                        if err == Error::Profile {
                            p.lost = Some(id);
                        }
                        p.change(err.text(), Warning);
                    }
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::browser::Engine;
    use crate::core::model::{Edition, PlatformKind};

    fn fixture() -> (PlatformId, Vec<Binding>) {
        let id = PlatformId::new(PlatformKind::Qoder, Edition::China);
        let entries = (Engine::fixture().discover)()
            .unwrap()
            .into_iter()
            .take(2)
            .enumerate()
            .map(|(i, profile)| Binding {
                id: format!("{i:024x}"),
                alias: format!("测试别名 {i}"),
                profile,
            })
            .collect();
        (id, entries)
    }

    #[test]
    fn multiple_saved_aliases_wait_for_an_explicit_selection() {
        let (id, entries) = fixture();
        let mut book = Book::new([id]);
        book.apply(Event::Load(id, Ok(entries.clone())));
        assert!(book.view(id).unwrap().selected.is_none());
        assert!(book.launch(id, &entries[0].id).is_none());
        assert!(book.select(id, &entries[1].id));
        assert!(book.launch(id, &entries[0].id).is_none());
        assert_eq!(
            book.launch(id, &entries[1].id).unwrap().1,
            entries[1].profile
        );
    }

    #[test]
    fn deletion_does_not_default_to_the_remaining_alias() {
        let (id, mut entries) = fixture();
        let mut book = Book::new([id]);
        book.apply(Event::Load(id, Ok(entries.clone())));
        let removal = entries.pop().unwrap();
        assert!(book.select(id, &removal.id));
        let (_, ticket) = book.remove(id, &removal.id).unwrap();
        book.apply(Event::Save {
            platform: id,
            ticket,
            result: Ok((entries.clone(), None)),
            open: false,
        });
        assert!(book.view(id).unwrap().selected.is_none());
        assert!(book.launch(id, &entries[0].id).is_none());

        let mut restarted = Book::new([id]);
        restarted.apply(Event::Load(id, Ok(entries.clone())));
        assert_eq!(
            restarted.view(id).unwrap().selected.as_deref(),
            Some(entries[0].id.as_str())
        );
    }
}
