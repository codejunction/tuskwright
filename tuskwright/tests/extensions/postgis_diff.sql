SET search_path = pg_catalog;

-- DEPCY: This INDEX places_location depends on the COLUMN: public.places.location

DROP INDEX public.places_location;

ALTER TABLE public.places
	ALTER COLUMN location TYPE public.geometry(PointZ,4326) USING location::public.geometry(PointZ,4326); /* TYPE change - table: public.places original: public.geometry(Point,4326) new: public.geometry(PointZ,4326) */

CREATE INDEX places_location ON public.places USING gist (location);
