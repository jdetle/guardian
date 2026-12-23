-- One tenant, half-open ingestion window. No session or user keys leave this query.
-- The old AgentDDS relay emitted exactly one grouped navigation per page.
-- Preserve these views when a window spans the switch to native page records.
WITH raw AS (
 SELECT *, CASE WHEN tenant_id='agentdds' AND kind='event'
   AND envelope->>'name'='navigation.viewed' AND envelope#>>'{resource,service_name}'='agentdds-web'
   THEN CASE envelope#>>'{attributes,page}'
     WHEN 'home' THEN '/' WHEN 'pricing' THEN '/pricing' WHEN 'privacy' THEN '/privacy'
     WHEN 'auth' THEN '/auth/*' WHEN 'recruiting' THEN '/account/recruiting' ELSE '/(other)' END
   END AS old_path
 FROM raw_envelopes WHERE tenant_id=$1 AND ingested_at >= $2 AND ingested_at < $3
 AND (kind IN ('page','bug') OR (kind='event' AND envelope->>'name' IN ('navigation.viewed','web_vitals',$4)))
), records AS MATERIALIZED (
 SELECT ingested_at AS t, CASE WHEN old_path IS NULL THEN kind ELSE 'page' END AS kind, old_path, signal_id, envelope->>'name' AS name,
   coalesce('u:' || nullif(envelope#>>'{identity,distinct_id}',''),
            'a:' || nullif(envelope#>>'{identity,anonymous_id}','')) AS uid,
   -- The PostHog relay retains the session in the original properties.
   -- Prefer canonical identity when present, including on goal events.
   coalesce(nullif(envelope#>>'{identity,session_id}',''),
     CASE WHEN source='posthog' AND jsonb_typeof(envelope#>'{body,$session_id}')='string'
       THEN nullif(btrim(envelope#>>'{body,$session_id}'),'') END) AS sid,
   coalesce(old_path, nullif(envelope#>>'{context,pathname}',''), nullif(envelope#>>'{context,current_url}',''),
            nullif(envelope#>>'{attributes,pathname}',''),
            CASE WHEN envelope->>'name' LIKE '/%' THEN envelope->>'name' END) AS url,
   envelope#>>'{context,referrer}' AS ref,
   lower(substring(envelope#>>'{context,current_url}' from '(?i)^https?://([^/?#:]+)')) AS host,
   coalesce(envelope#>>'{context,user_agent}','') ~* '(bot|crawler|spider|headless|synthetic)' AS robot,
   coalesce(envelope#>>'{bug,message}', '') || ' ' || coalesce(envelope->>'name','') AS title,
   coalesce(source,'own') AS source
 FROM raw
), normalized AS (
 SELECT *, CASE WHEN url ~* '^(https?://[^/]+)?/' OR url ~* '^https?://'
   THEN coalesce(nullif(regexp_replace(regexp_replace(url,'[?#].*$',''),'(?i)^https?://[^/]*',''),''),'/')
   ELSE '(unknown)' END AS path,
   CASE WHEN ref='$direct' THEN 'Direct' WHEN ref IS NULL OR ref='' THEN 'Unknown'
     WHEN ref LIKE '/%' OR lower(substring(ref from '(?i)^(?:https?://)?([^/?#:]+)'))=host THEN 'Internal'
     ELSE coalesce(lower(substring(ref from '(?i)^(?:https?://)?([a-z0-9.-]+)(?:[/:?#]|$)')),'Unknown') END AS domain
 FROM records WHERE kind='page' OR (kind='event' AND name='navigation.viewed'
   AND NOT EXISTS (SELECT 1 FROM records WHERE kind='page'))
), pages AS MATERIALIZED (
 SELECT *, CASE WHEN robot OR name LIKE 'synthetic.%' THEN 'Automation'
   WHEN path ~* '^/verify(/|$)' THEN 'Verification'
   WHEN path ~* 'sitemap|^/robots[.]txt$' THEN 'Crawlers'
   WHEN path='(unknown)' THEN 'Unknown' ELSE 'Content' END AS segment
 FROM normalized
), first_page AS (
 SELECT DISTINCT ON (sid) sid, t, path, domain, segment
 FROM pages WHERE sid IS NOT NULL AND segment NOT IN ('Automation','Crawlers')
 ORDER BY sid,t,signal_id
), goals AS (
 SELECT sid,max(t) AS last_goal FROM records WHERE kind='event' AND name=$4 AND sid IS NOT NULL GROUP BY sid
), sessions AS (
 SELECT f.*, coalesce(g.last_goal>f.t,false) AS converted,
   coalesce(c.last_content>f.t,false) AS continued
 FROM first_page f LEFT JOIN goals g USING(sid)
 LEFT JOIN (SELECT sid,max(t) AS last_content FROM pages WHERE segment='Content' GROUP BY sid) c USING(sid)
), dimensions AS (
 SELECT dim, key, count(*) AS count, NULL::bigint AS goals FROM pages
 CROSS JOIN LATERAL (VALUES ('paths',left(path,300)),('refs',domain),('segments',segment),('sources',source)) d(dim,key)
 GROUP BY dim,key
 UNION ALL
 SELECT dim,key,count(*),count(*) FILTER (WHERE converted) FROM sessions
 CROSS JOIN LATERAL (VALUES ('landing',left(path,300)),('acquisition',domain)) d(dim,key)
 GROUP BY dim,key
), lists AS (
 SELECT dim,jsonb_agg(jsonb_build_object('key',key,'count',count,'goals',goals) ORDER BY count DESC,key) AS items
 FROM (SELECT *,row_number() OVER (PARTITION BY dim ORDER BY count DESC,key) AS rank FROM dimensions) ranked
 WHERE rank<=100 GROUP BY dim
)
SELECT jsonb_build_object(
 'pages',count(*),'ids',count(DISTINCT uid),'identified',count(uid),
 'last',floor(extract(epoch FROM max(t))*1000),
 'legacyPages',count(old_path),
 'navigation',count(*) FILTER (WHERE kind='event'),
 'sessions',(SELECT count(*) FROM sessions),
 'converted',(SELECT count(*) FROM sessions WHERE converted),
 'identifiedGoals',(SELECT count(uid) FROM records WHERE kind='event' AND name=$4),
 'sessionGoals',(SELECT count(sid) FROM records WHERE kind='event' AND name=$4),
 'verifyStarts',(SELECT count(*) FROM sessions WHERE segment='Verification'),
 'continued',(SELECT count(*) FROM sessions WHERE segment='Verification' AND continued),
 'goals',(SELECT count(*) FROM records WHERE kind='event' AND name=$4),
 'vitals',(SELECT count(*) FROM records WHERE name='web_vitals'),
 'issues',(SELECT count(*) FROM records WHERE kind='bug' AND coalesce(title,'') !~* 'canary|startup probe|synthetic'),
 'affected',(SELECT count(DISTINCT uid) FROM records WHERE kind='bug' AND coalesce(title,'') !~* 'canary|startup probe|synthetic'),
 'trend',(SELECT jsonb_agg(jsonb_build_object('key',bucket,'count',n) ORDER BY bucket)
   FROM (SELECT floor(extract(epoch FROM (t-$2::timestamptz)) / $5::float8)::int AS bucket,count(*) AS n FROM pages GROUP BY 1) b)
) || coalesce((SELECT jsonb_object_agg(dim,items) FROM lists),'{}'::jsonb) FROM pages
