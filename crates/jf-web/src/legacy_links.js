(function () {
  var hash = location.hash;
  if (!/^#!?\//.test(hash)) return;
  var route = hash.replace(/^#!?\//, "").split("?")[0];
  var query = new URLSearchParams(hash.split("?")[1] || "");
  var id = query.get("id");
  var parent = query.get("parentId") || query.get("topParentId");
  var target = null;
  if (route.indexOf("details") === 0 && id) target = "web/item/" + id;
  else if (parent) target = "web/library/" + parent;
  if (target) location.replace(target);
  else history.replaceState(null, "", location.pathname + location.search);
})();
