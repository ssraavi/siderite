CREATE TABLE todos (
    id INTEGER PRIMARY KEY,
    title TEXT NOT NULL,
    note TEXT,
    done BOOLEAN NOT NULL,
    due TIMESTAMP
);
CREATE TABLE tags (todo_id INTEGER NOT NULL, label TEXT NOT NULL);
