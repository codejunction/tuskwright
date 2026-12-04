CREATE EXTENSION IF NOT EXISTS postgis WITH SCHEMA public;
CREATE EXTENSION IF NOT EXISTS pg_trgm WITH SCHEMA public;
CREATE EXTENSION IF NOT EXISTS citext WITH SCHEMA public;
CREATE EXTENSION IF NOT EXISTS hstore WITH SCHEMA public;
CREATE EXTENSION IF NOT EXISTS "uuid-ossp" WITH SCHEMA public;
CREATE EXTENSION IF NOT EXISTS pgcrypto WITH SCHEMA public;
CREATE TABLE public.places (
    id uuid DEFAULT public.uuid_generate_v4() NOT NULL,
    name public.citext NOT NULL,
    tags public.hstore,
    location public.geometry(PointZ,4326),
    area public.geography(MultiPolygon,4326),
    secret bytea DEFAULT public.gen_random_bytes(16)
);
CREATE INDEX places_name_trgm ON public.places USING gin (name public.gin_trgm_ops);
CREATE INDEX places_location ON public.places USING gist (location);
CREATE INDEX places_tags ON public.places USING gin (tags);
