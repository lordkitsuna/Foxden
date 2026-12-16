-- Jellyfin's NormalizedUsername: the name upper-cased with .NET's
-- ToUpperInvariant, written by the application. The old unique index used
-- lower(), which under the C locale (no ICU) folds ASCII only.

ALTER TABLE users ADD COLUMN normalized_username text;
UPDATE users SET normalized_username = upper(username);
ALTER TABLE users ALTER COLUMN normalized_username SET NOT NULL;
DROP INDEX users_username_ci;
CREATE UNIQUE INDEX users_normalized_username ON users (normalized_username);

-- Fallback for rows inserted without it (raw SQL, imports); the application
-- always writes the .NET-style value itself.
CREATE FUNCTION users_default_normalized_username() RETURNS trigger
    LANGUAGE plpgsql AS $$
BEGIN
    NEW.normalized_username := coalesce(NEW.normalized_username, upper(NEW.username));
    RETURN NEW;
END;
$$;

CREATE TRIGGER users_default_normalized_username
    BEFORE INSERT ON users
    FOR EACH ROW EXECUTE FUNCTION users_default_normalized_username();
