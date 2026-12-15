//! 工作台纯布局：客户区尺寸 + DPI → 各界面的物理像素矩形。
//! 绘制、命中与子控件摆放共用同一份结果；狭窄或较矮时自动切换紧凑密度与换行。

use super::tokens::{self as t, Density, Scale};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Bounds {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Bounds {
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    pub const fn width(self) -> i32 {
        self.right - self.left
    }

    pub const fn height(self) -> i32 {
        self.bottom - self.top
    }

    pub const fn is_empty(self) -> bool {
        self.right <= self.left || self.bottom <= self.top
    }

    pub const fn inset(self, dx: i32, dy: i32) -> Self {
        Self {
            left: self.left + dx,
            top: self.top + dy,
            right: self.right - dx,
            bottom: self.bottom - dy,
        }
    }

    /// 与另一矩形是否在像素上相交（边贴边不算重叠）。
    #[cfg(test)]
    pub const fn intersects(self, other: Self) -> bool {
        self.left < other.right
            && other.left < self.right
            && self.top < other.bottom
            && other.top < self.bottom
    }

    pub fn to_rect(self) -> windows_sys::Win32::Foundation::RECT {
        windows_sys::Win32::Foundation::RECT {
            left: self.left,
            top: self.top,
            right: self.right,
            bottom: self.bottom,
        }
    }
}

/// 隐藏的控件一律使用空矩形；不把 8 个区服挤进最小窗的同一行。
#[derive(Clone, Debug)]
pub(crate) struct Layout {
    pub rail: i32,
    pub platforms: Vec<Bounds>,
    pub picker: Bounds,
    pub title: Bounds,
    pub subtitle: Bounds,
    pub refresh: Bounds,
    pub import: Bounds,
    pub add: Bounds,
    pub heading: Bounds,
    pub list: Bounds,
    pub detail: Bounds,
    pub switch: Bounds,
    pub claim: Bounds,
    pub more: Bounds,
    pub notice: Bounds,
    pub row_height: i32,
    pub focus_pad: i32,
    pub margin: i32,
}

impl Layout {
    pub fn button_body(&self, outer: Bounds) -> Bounds {
        outer.inset(self.focus_pad, self.focus_pad)
    }
    pub fn empty_area(&self) -> Bounds {
        Bounds::new(
            self.heading.left,
            self.heading.top,
            self.heading.right,
            self.notice.top,
        )
    }
}

pub(crate) fn compute(width: i32, height: i32, scale: Scale, count: usize) -> Layout {
    let px = |x| scale.px(x);
    let compact = width < px(640) || height < px(480);
    let m = if compact {
        Density::Compact
    } else {
        Density::Regular
    }
    .metrics();
    let margin = px(m.inset);
    let gap = px(m.gap);
    let pad = px(t::FOCUS_WIDTH + t::FOCUS_OFFSET);
    let bh = px(m.control) + 2 * pad;
    let nav = width >= px(840) && height >= px(136 + count as i32 * 48);
    let rail = if nav { px(216) } else { 0 };
    let platforms = if nav {
        (0..count)
            .map(|n| {
                let y = 112 + n as i32 * 48;
                Bounds::new(px(t::SPACE[2]), px(y), rail - px(t::SPACE[2]), px(y + 46))
            })
            .collect()
    } else {
        Vec::new()
    };
    let left = rail + margin;
    let right = width - margin;
    let narrow = right - left < px(528);
    let top = if compact { px(t::SPACE[2]) } else { margin };
    let mut x = right + pad;
    let mut button = |w: i32| {
        let b = Bounds::new(x - px(w), top, x, top + bh);
        x = b.left - px(t::SPACE[1]);
        b
    };
    let add = button(if narrow { 74 } else { 108 });
    let import = if narrow {
        Bounds::default()
    } else {
        button(118)
    };
    let refresh = button(if narrow { 60 } else { 84 });
    let title_right = refresh.left - px(t::SPACE[2]);
    let title = if nav {
        Bounds::new(left, top, title_right, top + px(t::TITLE.line))
    } else {
        Bounds::default()
    };
    let picker = if nav {
        Bounds::default()
    } else {
        Bounds::new(left - pad, top, title_right.min(left + px(220)), top + bh)
    };
    let save = if height < px(332) { px(t::SPACE[1]) } else { 0 };
    let sub_top = if nav {
        title.bottom
    } else {
        picker.bottom + px(t::SPACE[1]) - save
    };
    let subtitle = Bounds::new(
        left,
        sub_top,
        if nav { title_right } else { right },
        sub_top + px(t::CAPTION.line),
    );
    let head_top = subtitle.bottom + gap - save;
    let heading = Bounds::new(
        left,
        head_top,
        right,
        head_top + px(if compact { 28 } else { 42 }),
    );
    let notice = Bounds::new(
        left,
        height - px(2 * t::CAPTION.line + t::SPACE[2]),
        right,
        height,
    );
    let by = notice.top - bh - px(t::SPACE[2]) + save;
    let switch = Bounds::new(
        right + pad - px(if narrow { 110 } else { 132 }),
        by,
        right + pad,
        by + bh,
    );
    let claim = Bounds::new(
        switch.left - px(if narrow { 112 } else { 126 }),
        by,
        switch.left - px(t::SPACE[1]),
        by + bh,
    );
    let more = Bounds::new(
        claim.left - px(84),
        by,
        claim.left - px(t::SPACE[1]),
        by + bh,
    );
    let detail = if narrow {
        Bounds::default()
    } else {
        Bounds::new(left, by, more.left - gap, by + bh)
    };
    let list = Bounds::new(left, heading.bottom, right, by - gap);
    Layout {
        rail,
        platforms,
        picker,
        title,
        subtitle,
        refresh,
        import,
        add,
        heading,
        list,
        detail,
        switch,
        claim,
        more,
        notice,
        row_height: px(m.row + if compact { 0 } else { t::SPACE[2] }),
        focus_pad: pad,
        margin,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_platforms_or_a_single_picker_with_at_least_two_accounts() {
        for dpi in [96, 120, 144, 168, 192] {
            let s = Scale::new(dpi);
            for width in [
                360, 380, 480, 550, 560, 590, 620, 639, 640, 720, 839, 840, 960, 1920,
            ] {
                for height in [300, 360, 479, 480, 519, 520, 640, 1080] {
                    let (w, h) = (s.px(width), s.px(height));
                    let l = compute(w, h, s, 8);
                    assert!(
                        l.list.height() >= 2 * l.row_height,
                        "{width} × {height} @ {dpi}: {l:?}"
                    );
                    assert_eq!(l.platforms.len(), if l.picker.is_empty() { 8 } else { 0 });
                    if !l.picker.is_empty() {
                        assert!(l.picker.width() >= s.px(180));
                    }
                    let mut rects = vec![
                        l.picker, l.title, l.subtitle, l.refresh, l.add, l.import, l.heading,
                        l.list, l.more, l.claim, l.switch, l.detail, l.notice,
                    ];
                    rects.extend_from_slice(&l.platforms);
                    rects.retain(|b| *b != Bounds::default());
                    for (index, r) in rects.iter().enumerate() {
                        assert!(
                            !r.is_empty()
                                && r.left >= 0
                                && r.top >= 0
                                && r.right <= w
                                && r.bottom <= h,
                            "{r:?} in {l:?}"
                        );
                        for other in &rects[index + 1..] {
                            assert!(!r.intersects(*other), "{r:?} vs {other:?}");
                        }
                    }
                    assert!(l.button_body(l.switch).height() >= s.px(32));
                    assert_eq!(l.focus_pad, s.px(t::FOCUS_OFFSET + t::FOCUS_WIDTH));
                    assert_eq!(
                        l.margin,
                        s.px(if width < 640 || height < 480 { 16 } else { 24 })
                    );
                    if width >= 960 && height >= 640 {
                        assert_eq!(l.platforms.len(), 8);
                        assert!(l.list.height() >= 5 * l.row_height);
                    }
                }
            }
        }
    }
}
