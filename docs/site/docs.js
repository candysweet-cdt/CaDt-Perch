// 文档页（/docs、/docs/gui、/docs/cli、/docs/tui）共用脚本：主题切换、代码高亮与复制、
// 目录高亮、窄屏导航折叠。全部是渐进增强，禁用脚本时页面照常可读。
(() => {
  'use strict';
  const root = document.documentElement;

  // 右上角深浅主题切换：与首页共用 localStorage 的 perch-theme，默认浅色。
  const themeBtn = document.querySelector('.theme-toggle');
  if (themeBtn) {
    const sync = () => {
      const dark = root.dataset.theme === 'dark';
      const label = dark ? '切换到浅色模式' : '切换到深色模式';
      themeBtn.setAttribute('aria-label', label);
      themeBtn.setAttribute('aria-pressed', String(dark));
      themeBtn.title = label;
    };
    themeBtn.addEventListener('click', () => {
      root.dataset.theme = root.dataset.theme === 'dark' ? 'light' : 'dark';
      try { window.localStorage.setItem('perch-theme', root.dataset.theme); } catch (e) {}
      sync();
    });
    sync();
  }

  // 代码高亮：只对 <code data-lang="cmd|json"> 的纯文本做轻量着色。
  // 先转义再匹配，所以占位符匹配的是 &lt;…&gt;；不用 lookbehind，旧版 Safari 也能解析整个脚本。
  const escape = (text) => text.replace(/[&<>]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;' }[c]));
  const span = (cls, text) => '<span class="' + cls + '">' + text + '</span>';
  const LANG = {
    // 命令行：选项绿色、<占位> 琥珀；选项前面必须是行首、空白或 [，避免把 cadt-perch 里的 -p 当成选项。
    cmd: (text) => escape(text).replace(
      /(&lt;[^&\n]*?&gt;)|(^|[\s\[])(--?[a-zA-Z][\w-]*)/gm,
      (m, variable, before, flag) => (variable ? span('tok-var', variable) : before + span('tok-flag', flag)),
    ),
    // JSON：键绿色、字符串琥珀、数字与 true / false / null 蓝色。
    json: (text) => escape(text).replace(
      /("(?:[^"\\\n]|\\.)*")(\s*:)?|\b(true|false|null)\b|(-?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?)/g,
      (m, str, colon, keyword, number) => {
        if (str) return colon ? span('tok-key', str) + colon : span('tok-str', str);
        return span('tok-num', keyword || number);
      },
    ),
  };
  document.querySelectorAll('pre > code[data-lang]').forEach((code) => {
    const paint = LANG[code.dataset.lang];
    if (paint) code.innerHTML = paint(code.textContent);
  });

  // 复制按钮：只给命令块加，输出块（.code-out）不加；复制的是去掉高亮标签的纯文本。
  const copyText = async (text) => {
    if (navigator.clipboard && window.isSecureContext) return navigator.clipboard.writeText(text);
    // file:// 或旧浏览器没有异步剪贴板：退回一次性的文本域。
    const area = document.createElement('textarea');
    area.value = text;
    area.setAttribute('readonly', '');
    area.style.position = 'fixed';
    area.style.opacity = '0';
    document.body.appendChild(area);
    area.select();
    const done = document.execCommand('copy');
    area.remove();
    if (!done) throw new Error('copy failed');
  };
  document.querySelectorAll('.code:not(.code-out)').forEach((block) => {
    const code = block.querySelector('pre > code');
    if (!code) return;
    const button = document.createElement('button');
    button.type = 'button';
    button.className = 'code-copy';
    button.setAttribute('aria-label', '复制这段命令');
    button.innerHTML = '<svg viewBox="0 0 24 24" aria-hidden="true"><rect x="9" y="9" width="11" height="11" rx="2"/><path d="M5 15V6a2 2 0 0 1 2-2h9"/></svg><span>复制</span>';
    const label = () => button.querySelector('span');
    let timer = 0;
    button.addEventListener('click', async () => {
      try {
        await copyText(code.textContent);
        button.classList.add('is-done');
        label().textContent = '已复制';
      } catch (e) {
        label().textContent = '请手动复制';
      }
      window.clearTimeout(timer);
      timer = window.setTimeout(() => {
        button.classList.remove('is-done');
        label().textContent = '复制';
      }, 1600);
    });
    block.appendChild(button);
  });

  // 文档导航：宽屏常驻展开，窄屏可折叠；从窄变宽时重新展开，窄屏点目录项后自动收起。
  const nav = document.querySelector('.docs-nav');
  if (nav) {
    const wide = window.matchMedia('(min-width: 64rem)');
    if (!wide.matches) nav.open = false;
    if (wide.addEventListener) {
      wide.addEventListener('change', (e) => { if (e.matches) nav.open = true; });
    }
    nav.addEventListener('click', (e) => {
      if (!wide.matches && e.target.closest('a[href^="#"]')) nav.open = false;
    });
  }

  // 本页目录高亮：滚动到哪个章节，侧栏对应项亮起左侧竖条（与首页导航同一口径）。
  const links = Array.from(document.querySelectorAll('.docs-nav-toc a[href^="#"]'));
  const items = links
    .map((a) => [document.getElementById(a.getAttribute('href').slice(1)), a])
    .filter(([target]) => target);
  if (items.length) {
    let ticking = false;
    const update = () => {
      ticking = false;
      const line = window.innerHeight * 0.38;
      let active = null;
      for (const [target] of items) {
        if (target.getBoundingClientRect().top <= line) active = target;
      }
      for (const [target, a] of items) a.classList.toggle('is-active', target === active);
    };
    const onScroll = () => {
      if (!ticking) {
        ticking = true;
        window.requestAnimationFrame(update);
      }
    };
    window.addEventListener('scroll', onScroll, { passive: true });
    window.addEventListener('resize', onScroll);
    update();
  }
})();
