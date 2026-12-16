# 0068. No books or photos

## Context

Jellyfin 10.11 offers a books library (ebooks, comics and audiobooks
as `Book` and `AudioBook` items) and scans photos in its "Home videos
and photos" library (`Photo` and `PhotoAlbum` items, `EnablePhotos`).
Its web client reads books and shows photos in a slideshow. Dedicated
tools do both far better. The user decided on 2026-12-14 to leave them
out.

## Decision

- No books or photos are scanned: books libraries have no resolver,
  and home video libraries scan videos only (`EnablePhotos` is
  accepted and ignored).
- Clients see empty answers, never errors. A books library can still
  be created by another client or the importer, and it stays empty.
  Queries for `Book`, `AudioBook`, `Photo` and `PhotoAlbum` answer
  empty lists.
- foxden-web does not offer books when adding a library, and it labels
  home video libraries "Videos" (jellyfin-web's `HeaderVideos`). There
  is no book reader and no photo viewer.

## Consequences

Users who keep books or photos in Jellyfin need another tool for them
(an ebook server, a photo library). The importer brings over those
libraries but leaves their books and photos out. Supporting them
later means a new ADR.
