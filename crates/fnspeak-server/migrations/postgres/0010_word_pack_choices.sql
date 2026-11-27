-- Which word packs a user has turned on or off, per platform (macos, ios,
-- windows). Only explicit choices are stored; a missing row means the
-- pack's own default. The newest updated_at for a cell wins.
CREATE TABLE word_pack_choices (
    user_id    TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    pack_id    TEXT NOT NULL,
    platform   TEXT NOT NULL,
    enabled    BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    PRIMARY KEY (user_id, pack_id, platform)
);
