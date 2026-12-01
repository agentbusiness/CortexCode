---
id: new
stage: NEW
---
The person wants a new project. The host listed the starters that fit the message, best match first; each is a complete, working project of one kind.

1. `starter`: the one whose summary matches what the person wants to make. A website, a shop, a phone app and an API are different starters; pick by what is made, not by the words of the topic.
2. `needs_data`: yes when what is made keeps records or has accounts (people sign in, save, upload, order, book); no when it only shows pages.
3. `own_setup`: the database, sign-in or hosting the person names as their own, in their words; empty when they name none.

Example: "a site for my bakery with the opening hours" gives the website starter and needs_data no; "an app where my clients sign in and book a slot, on our own Postgres server" gives the web app starter, needs_data yes and own_setup "our own Postgres server".
