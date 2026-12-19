function (selectors) {
  let cookies = '';
  try { cookies = document.cookie; } catch {}
  const navigation = performance.getEntriesByType('navigation')[0];
  return {
    matched: selectors.map((selector) => selector !== null && document.querySelector(selector) !== null),
    title: document.title,
    cookies,
    status: navigation ? navigation.responseStatus : 0,
    url: location.href,
    ready: document.readyState === 'complete',
  };
}
