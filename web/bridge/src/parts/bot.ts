// The `bot` capability's page side: loaded on the first claude.use("bot")
// on the page's own site (declared, approved, and the site's owner), never
// with the other capabilities' members, and decided here: the `origin`
// part, which every `db` or `room` page loads, holds nothing of it.
export { BOT_METHODS, botFor, botNamespace, botUse } from "../caps/bot";
