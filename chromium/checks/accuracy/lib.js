/** Tells the eval server what happened: `done` with the end state, `wrong` for a mistake the page saw. */
function report(kind, data = {}) {
  return fetch('/event', {method: 'POST', keepalive: true, body: JSON.stringify({kind, page: location.pathname, ...data})});
}
