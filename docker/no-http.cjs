"use strict";
// Playwright's server tells the token to anyone who asks for /json, and has no option against it.
const { Server } = require("node:http");
const { emit } = Server.prototype;
Server.prototype.emit = function (name, ...args) {
  if (name !== "request") return emit.call(this, name, ...args);
  args[1].writeHead(404).end();
  return true;
};
