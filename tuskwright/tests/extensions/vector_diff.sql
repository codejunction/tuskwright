SET search_path = pg_catalog;

ALTER TABLE public.items
	ADD COLUMN embedding public.vector(1536);

ALTER TABLE public.items
	ADD COLUMN half public.halfvec(768);

ALTER TABLE public.items
	ADD COLUMN sparse public.sparsevec(30000);

CREATE OR REPLACE FUNCTION public.nearest(q public.vector, k integer) RETURNS SETOF public.items
    LANGUAGE sql STABLE
    AS $$ SELECT * FROM public.items ORDER BY embedding <=> q LIMIT k $$;

CREATE INDEX items_embedding_hnsw ON public.items USING hnsw (embedding public.vector_cosine_ops)
WITH (m='16', ef_construction='64');

CREATE INDEX items_embedding_ivf ON public.items USING ivfflat (embedding public.vector_l2_ops)
WITH (lists='100');

CREATE VIEW public.close_pairs AS
	SELECT a.id AS a, b.id AS b, (a.embedding <-> b.embedding) AS dist
   FROM public.items a, public.items b
  WHERE a.id < b.id;
