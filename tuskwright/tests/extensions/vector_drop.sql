SET search_path = pg_catalog;

DROP VIEW public.close_pairs;

ALTER TABLE public.items
	DROP CONSTRAINT items_pkey;

DROP INDEX public.items_embedding_hnsw;

DROP INDEX public.items_embedding_ivf;

DROP FUNCTION public.nearest(q public.vector, k integer);

DROP TABLE public.items;

DROP EXTENSION vector;
