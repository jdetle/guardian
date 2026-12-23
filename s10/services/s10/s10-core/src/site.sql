-- One tenant, half-open ingestion window. Never export identity keys.
, sample AS MATERIALIZED (
 SELECT ingested_at AS t, CASE WHEN old_path IS NULL THEN kind ELSE 'page' END AS kind,
   old_path, signal_id, envelope->>'name' AS name, is_test, audience_class,
   coalesce('u:' || nullif(envelope#>>'{identity,distinct_id}',''),
            'a:' || nullif(envelope#>>'{identity,anonymous_id}','')) AS uid,
   coalesce(nullif(envelope#>>'{identity,session_id}',''),original_session) AS sid,
   coalesce(old_path,nullif(envelope#>>'{context,pathname}',''), nullif(envelope#>>'{context,current_url}',''),
            nullif(envelope#>>'{attributes,pathname}',''),
            CASE WHEN envelope->>'name' LIKE '/%' THEN envelope->>'name' END) AS url,
   envelope#>>'{context,referrer}' AS ref,
   lower(substring(envelope#>>'{context,current_url}' from '(?i)^https?://([^/?#:]+)')) AS host,
   coalesce(envelope#>>'{context,user_agent}','') ~* '(bot|crawler|spider|headless|synthetic)' AS robot,
   coalesce(envelope#>>'{bug,message}', '') || ' ' || coalesce(envelope->>'name','') AS title,
   coalesce(source,'own') AS source
 FROM scored WHERE tenant_id=$1 AND ingested_at >= $2 AND ingested_at < $3
 AND (kind IN ('page','bug') OR (kind='event' AND envelope->>'name' IN ('navigation.viewed','web_vitals',$4)))
), records AS MATERIALIZED (
 SELECT * FROM sample WHERE audience_class IN ('likely','unknown')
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
 -- First rollout of the consent-aware tracker. Earlier anonymous views
 -- remain part of page totals but could never carry a visit ID.
 SELECT *, old_path IS NULL AND CASE WHEN $1='automate-ethically' THEN t >= timestamptz '2026-12-23 17:24:28+00'
   WHEN $1='lovelace' THEN t >= timestamptz '2026-12-23 17:25:15+00' ELSE true END AS current_tracking,
   CASE WHEN robot OR name LIKE 'synthetic.%' THEN 'Automation'
   WHEN path ~* '^/verify(/|$)' THEN 'Verification'
   WHEN path ~* 'sitemap|^/robots[.]txt$' THEN 'Crawlers'
   WHEN path='(unknown)' THEN 'Unknown' ELSE 'Content' END AS segment
 FROM normalized
), activity AS (
 SELECT sid,t,path,domain,segment,signal_id,false AS goal
 FROM pages WHERE sid IS NOT NULL AND segment NOT IN ('Automation','Crawlers')
 UNION ALL
 SELECT sid,t,NULL,NULL,NULL,signal_id,true FROM records
 WHERE kind='event' AND name=$4 AND sid IS NOT NULL
), first_activity AS (
 SELECT DISTINCT ON (sid) sid,t,path,domain,segment,
   coalesce(max(t) FILTER (WHERE goal) OVER visit>t,false) AS converted,
   coalesce(max(t) FILTER (WHERE segment='Content') OVER visit>t,false) AS continued
 FROM activity WINDOW visit AS (PARTITION BY sid)
 ORDER BY sid,goal,t,signal_id
), sessions AS (
 SELECT * FROM first_activity WHERE segment IS NOT NULL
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
 'traffic',(SELECT jsonb_object_agg(label,jsonb_build_object('pages',n,'ids',ids,'sessions',sessions))
   FROM (SELECT audience_class AS label,count(*) AS n,count(DISTINCT uid) AS ids,count(DISTINCT sid) AS sessions
         FROM sample WHERE kind='page' GROUP BY audience_class) c),
 'excludedTests',(SELECT count(*) FROM sample WHERE kind='page' AND is_test),
 'currentPages',count(*) FILTER (WHERE current_tracking),
 'currentIdentified',count(uid) FILTER (WHERE current_tracking),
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
