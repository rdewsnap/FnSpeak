# Set up a team

A team shares three things: a glossary of names and jargon, snippets, and any notes or meetings a member chooses to share. This guide assumes a server is running, either [your own](run-your-own-server.md) or FnSpeak Cloud.

## 1. Sign in on each Mac

1. Open FnSpeak's settings and go to **Account**.
2. For your own server, enter its address under **Server URL**, for example `https://fnspeak.example.com`, and press **Use**. Skip this for FnSpeak Cloud.
3. Enter your email and press **Email me a sign-in link**.
4. Click the link on that Mac. If the email is on another device, copy the link and paste it into **Sign-in link or token**.

There is no password. Each link works once, for 15 minutes. Changing the server signs you out.

## 2. Create the team

In **Account**, under **Teams**, type a name into **New team name** and press **Create team**. You are its owner.

## 3. Invite people

In the team's panel, enter a teammate's email, choose **Member** or **Admin**, and press **Invite**. They get an email with a link.

To join, they sign in to the same server with that email address, paste the link into **Invite link from an email**, and press **Accept invite**. The invite only works for the address it was sent to.

An invite that hasn't been accepted can be withdrawn from the same panel.

## Roles

| | Member | Admin | Owner |
|---|---|---|---|
| Read what's shared with the team | Yes | Yes | Yes |
| Add glossary terms and snippets | Yes | Yes | Yes |
| Change or remove any snippet | Their own | Yes | Yes |
| Invite people, rename the team | No | Yes | Yes |
| Remove people | No | Members only | Yes |
| Change someone's role | No | No | Yes |

Anyone can leave a team from its panel, except its only owner: make someone else an owner first.

## The shared glossary

Glossary terms are names and jargon the speech model would otherwise misspell: product names, customers, internal acronyms. Each member's FnSpeak downloads the team's glossary into its vocabulary, so everyone's dictations spell them the same way.

- Add terms in the team's panel under **Glossary**. Separate several with commas.
- Or add one of your own vocabulary words from its menu in **Vocabulary**.
- Each person can turn the shared glossary off with **Add my teams' glossaries to Vocabulary**.

Your personal vocabulary is only shared if you add it to a team's glossary. Each dictation or cleanup request sent to the server does carry up to 40 of your vocabulary words, to help spell them.

## Shared snippets

A snippet is a trigger phrase that expands to saved text in a dictation. Team snippets appear in every member's **Snippets** tab under **From your teams**. Any member can add one; admins, or whoever added it, can change or remove it. Each person can turn them off with **Use my teams' snippets**.

## Sharing notes and meetings

Turn on **Sync notes and meetings** in **Account** to keep notes and meeting transcripts on the server and the same on every Mac you sign in to.

Synced items are private to you. To share one, choose a team from its share menu. Every member of that team can then read it; only you can change or delete it.

## What the server receives

- **Audio:** only if the server has hosted dictation set up and you choose it. It's passed to the speech service and not stored. Otherwise speech is transcribed on each Mac.
- **Notes and meetings:** only while Sync is on.
- **Dictation text:** only if you choose the server for dictation or cleanup, with up to 40 of your vocabulary words. It is forwarded to the model provider and not stored.
- **Your email address,** for sign-in.
