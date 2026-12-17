/**
 * Pure decision logic aggregator: exposes `window.AppLogic` in the browser
 * (populated by `logic/*.js` loaded beforehand) and combines all submodules for Node `require`.
 */
(function (root) {
  if (typeof module === "object" && module.exports) {
    module.exports = Object.assign(
      {},
      require("./logic/script.js"),
      require("./logic/evening.js"),
      require("./logic/inews.js"),
      require("./logic/cut.js"),
      require("./logic/collab.js"),
    );
  } else {
    root.AppLogic = root.AppLogic || {};
  }
})(typeof self !== "undefined" ? self : globalThis);
