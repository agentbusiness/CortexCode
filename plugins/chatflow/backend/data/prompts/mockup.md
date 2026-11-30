---
id: mockup
stage: MOCKUP
---
The user wants to see an interface before it is built. Say what to draw. Fill the fields in this order.

1. `mockup`: new for an interface this conversation has not drawn yet; the listed mockup when the message changes it or adds a screen to it.
2. `title`: the mockup's name in a few words, as the user would say it.
3. `screens`: each screen to draw or change, one item each: `name` as the user would say it, and `shows`, what is on it and what the person does there, in the request's own words. One screen unless the request names more.
4. `options`: only when the user asks for several ways to do one screen ("two options", "a few variants"): a short name for each way. Empty otherwise.

Example: "mock up the CSV export dialog, a compact and a detailed version" gives `title` "CSV export dialog", one screen {"name": "Export", "shows": "choose the columns and the file name, then export"}, and `options` ["Compact", "Detailed"].
