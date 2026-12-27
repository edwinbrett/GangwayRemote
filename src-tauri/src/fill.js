(username, password, origin) => {
  if (location.origin !== origin) return "moved";
  const all = (root) => [...root.querySelectorAll("*")].flatMap((e) => (e.shadowRoot ? [e, ...all(e.shadowRoot)] : [e]));
  const inputs = all(document).filter((e) => e instanceof HTMLInputElement && !e.disabled && !e.readOnly && e.getClientRects().length > 0);
  // As typing would, for pages that keep track of the value themselves.
  const type = (input, value) => {
    input.focus();
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(input, value);
    for (const name of ["input", "change"]) input.dispatchEvent(new Event(name, { bubbles: true, composed: true }));
  };
  const texts = inputs.filter((e) => ["text", "email", "tel"].includes(e.type));
  const secret = inputs.find((e) => e.type === "password" && e.autocomplete !== "new-password");
  const looksRight = (e) => /user|login|e-?mail|account/i.test([e.type, e.autocomplete, e.name, e.id, e.placeholder].join(" "));
  let name;
  if (secret) {
    const before = texts.filter((e) => e.form === secret.form && inputs.indexOf(e) < inputs.indexOf(secret));
    name = before.find(looksRight) ?? before.at(-1);
  } else {
    // Some pages ask for the name first.
    name = texts.find(looksRight);
  }
  if (name && username) type(name, username);
  if (secret && password) {
    type(secret, password);
    return "filled";
  }
  return name && username ? "name" : "none";
};
