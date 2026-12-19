// Classes in the vendor scripts are global lexical bindings. Expose them to app.js.
if (typeof MxRipple !== 'undefined') window.MxRipple = MxRipple;
if (typeof MxTheme !== 'undefined') window.MxTheme = MxTheme;
if (typeof MxModal !== 'undefined') window.MxModal = MxModal;
if (typeof MxToast !== 'undefined') window.MxToast = MxToast;

try { window.MxRipple?.init?.(); } catch (_) {}

// MxTheme 只负责存取主题，不绑定按钮，也不恢复上次的选择：
// 这里恢复已保存的值（没有就保持 index.html 的深色默认），并接上切换按钮。
try {
  const saved = localStorage.getItem(MxTheme.KEY);
  MxTheme.set(saved === 'light' || saved === 'dark' ? saved : MxTheme.get());
} catch (_) {}

document.addEventListener('click', (e) => {
  if (e.target instanceof Element && e.target.closest('[data-theme-toggle]')) window.MxTheme.toggle();
});
